//! The UI event loop. Three sources feed one `select!`: the socket, the terminal, and a spinner
//! timer. State lives in [`App`], drawing lives in [`ui`], and this file owns only the wiring.

use crate::app::App;
use crate::keys;
use crate::keys::{Action, Scroll};
use crate::terminal::Session;
use crate::ui;
use anyhow::Result;
use crossterm::event::{Event, EventStream};
use magi_proto::{HarnessEvent, UiCommand};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;
use tokio::sync::mpsc;
use tokio_stream::StreamExt;

/// How the TUI left the session it was viewing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Exit {
    Detached,
    Stopped,
}

/// How long to wait before redialling a session that went away.
const RECONNECT_DELAY: Duration = Duration::from_millis(500);

/// Run the UI as a pure client until the user detaches or stops the session.
pub async fn run(
    socket: &Path,
    prompt: Option<String>,
    loaded: Option<crate::config::Loaded>,
    project: &str,
    launch: Launch,
) -> Result<Exit> {
    // Before anything reads a setting: `colour`, `glyph` and `metric` each hold their table in a
    // `OnceLock` the first read fills with defaults, and `adopt` after that is a no-op.
    if let Some(loaded) = &loaded {
        crate::config::adopt_ui(loaded);
    }
    let mut app = App::new();
    if let Some(loaded) = &loaded {
        app.about = crate::config::agents::descriptions(loaded);
        app.commands = loaded.config.commands.clone();
        app.mind = crate::config::mind(loaded);
        app.tools_program = crate::config::tooling_program(loaded);
        app.reader = crate::attachments::Reader::of(crate::config::tooling(loaded));
    }
    app.view_only = launch.view_only;
    // Whether casper answers is asked once, off the UI thread: the probe starts the program.
    let casper_up = Arc::new(std::sync::atomic::AtomicBool::new(false));
    if let Some(loaded) = &loaded {
        let program = crate::config::tooling(loaded).program;
        let up = Arc::clone(&casper_up);
        tokio::task::spawn_blocking(move || {
            up.store(
                !magi_tools::supplier::cards_from(&program).is_empty(),
                Ordering::Relaxed,
            );
        });
    }
    // What the configuration already allows, so a session taking a child on can lend it at once.
    if let Some(loaded) = &loaded {
        app.granted = crate::config::granted(loaded);
    }
    if let Some(info) = &launch.info {
        app.named = info
            .named
            .clone()
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| info.project.clone());
        app.siblings = [info.siblings[0], info.siblings[1], false];
        if !info.commands.is_empty() {
            app.commands = info.commands.clone();
        }
    } else {
        app.named = project.to_owned();
    }
    app.editor = magi_tui::Editor::with_history(crate::history::load());
    // Resolve catalog readiness off the startup path so the alternate screen opens immediately.
    let (no_model_tx, mut no_model_rx) = tokio::sync::oneshot::channel::<Option<String>>();
    let profile = launch.profile.clone();
    tokio::spawn(async move {
        let answer = if let Some(loaded) = loaded {
            let catalog = crate::config::catalog_with_profile(
                &loaded,
                magi_host::broker::cards(&crate::config::mind(&loaded)).await,
                profile.as_deref(),
            )
            .unwrap_or_else(|_| magi_host::catalog::Catalog::empty());
            crate::config::backend(&catalog)
                .is_none()
                .then(|| magi_host::no_model(&catalog))
        } else {
            None
        };
        let _ = no_model_tx.send(answer);
    });
    let mut no_model_pending = true;
    // A session holds the tool set it was built with, and one open across a config edit reports a
    // new tool as unregistered — which reads as a broken tool rather than a stale session.
    let edited = crate::config::edited_since_start(socket);
    if !edited.is_empty() {
        let names: Vec<String> = edited
            .iter()
            .filter_map(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
            .collect();
        app.notice_after_attach(format!(
            "This session started before {} changed. Quit and start magi again to pick it up.",
            names.join(", ")
        ));
    }
    let mut session = Session::open()?;
    // From here, not from the start of `main`: there is no screen until the alternate one is open.
    magi_tui::decrypt::begin();
    let mut terminal_events = EventStream::new();
    let mut anim_tick = tokio::time::interval(Duration::from_millis(magi_tui::metric::frame_ms()));
    anim_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut idle_tick = tokio::time::interval(Duration::from_millis(500));
    idle_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut agent_details = monitoring::Poller::new();
    let mut hangup = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::hangup()).ok();

    let (event_tx, mut event_rx) = mpsc::channel::<HarnessEvent>(256);
    let (command_tx, command_rx) = mpsc::channel::<UiCommand>(32);
    // A dropped connection produces no event, so events alone cannot tell "nothing is happening"
    // from "nothing can happen".
    let attached = Arc::new(std::sync::atomic::AtomicBool::new(false));

    // A watch, not a channel: somebody who pressed the arrow four times wants the fourth agent.
    let (target_tx, target_rx) = tokio::sync::watch::channel(socket.to_path_buf());
    tokio::spawn(connection_loop_with(
        socket.to_path_buf(),
        target_rx,
        event_tx,
        command_rx,
        app.cursor(),
        Arc::clone(&attached),
        app.view_only,
    ));

    // Periodically refresh host metadata, peer roster, and sibling status from the live host.
    let (meta_tx, mut meta_rx) = mpsc::channel::<(
        magi_gateway::sessions::SessionInfo,
        Vec<crate::melchior::Peer>,
    )>(2);
    let meta_target = target_tx.subscribe();
    let meta_task = tokio::spawn(async move {
        let mut poll = tokio::time::interval(Duration::from_secs(2));
        loop {
            poll.tick().await;
            let current = meta_target.borrow().clone();
            if let Some(info) = magi_gateway::sessions::probe(&current).await {
                let peers = crewing::peers_from_info(&info).await;
                if meta_tx.send((info, peers)).await.is_err() {
                    return;
                }
            }
        }
    });

    let mut held: Vec<UiCommand> = Vec::new();
    let seat = crate::config::seat();

    let path_cache = std::env::current_dir().ok().map(crate::paths::Cache::new);
    if let Some(cache) = path_cache.clone() {
        tokio::task::spawn_blocking(move || cache.warm());
    }
    let list_paths = |query: &str| {
        path_cache
            .as_ref()
            .map(|cache| cache.list(query))
            .unwrap_or_default()
    };

    // Sent once the connection task exists: the channel buffers it until after the attach.
    if let Some(text) = prompt {
        direct(
            &mut app,
            &command_tx,
            UiCommand::SubmitPrompt {
                images: Vec::new(),
                text,
                aside: seat.remind(String::new()),
            },
        )
        .await;
    }

    let mut dirty = true;
    let mut size = terminal_size();
    let mut last_draw = std::time::Instant::now();
    let mut stream_flush: Option<tokio::time::Instant> = None;
    let mut keys_held = false;
    let mut escaped = false;
    let mut shown = magi_tui::vim::Mode::Insert;
    let mut copied: Option<magi_tui::select::Selection> = None;
    let mut was_busy = false;
    let mut told_room = None;
    let mut told_float: Option<(u16, u16)> = None;
    let mut told_block: Option<(u16, u16)> = None;
    let exit;
    loop {
        let attached_now = attached.load(Ordering::Relaxed);
        if attached_now != app.connected {
            app.connected = attached_now;
            dirty = true;
        }
        let holding_now = app.holding().is_some();
        if holding_now != keys_held {
            crate::terminal::hold_keys(holding_now);
            keys_held = holding_now;
        }

        if dirty {
            let _ = session.terminal.autoresize();
            let mut room = told_room.unwrap_or_default();
            let drawn = session.draw(|frame| {
                let footer = footer_data(&app);
                app.queued = command_tx.max_capacity() - command_tx.capacity();
                room = ui::draw(frame, &mut app, &footer);
            })?;
            size = (drawn.area.width, drawn.area.height);
            last_draw = std::time::Instant::now();
            stream_flush = None;
            if told_room != Some(room) {
                told_room = Some(room);
                direct(
                    &mut app,
                    &command_tx,
                    UiCommand::Sized {
                        rows: Some(room),
                        cols: inner_of(size.0),
                        holds: crate::terminal::reports_holds(),
                    },
                )
                .await;
            }
            let (rows, cols) = float_room(size);
            if told_float != Some((rows, cols)) {
                told_float = Some((rows, cols));
                direct(&mut app, &command_tx, UiCommand::FloatSized { rows, cols }).await;
            }
            let (rows, cols) = block_room(size);
            if told_block != Some((rows, cols)) {
                told_block = Some((rows, cols));
                direct(&mut app, &command_tx, UiCommand::BlockSized { rows, cols }).await;
            }
            let copy = copied
                .take()
                .map(|sel| magi_tui::select::text(drawn.buffer, sel, drawn.area))
                .filter(|text| !text.is_empty());
            dirty = false;
            if shown != app.modal.mode {
                shown = app.modal.mode;
                let _ = crossterm::execute!(std::io::stdout(), crate::terminal::shape(shown));
            }
            if let Some(text) = copy {
                crate::clipboard::put(&text);
            }
        }

        tokio::select! {
            _ = async {
                match hangup.as_mut() {
                    Some(sig) => { sig.recv().await; }
                    None => std::future::pending::<()>().await,
                }
            } => {
                exit = Exit::Detached;
                break;
            }
            res = &mut no_model_rx, if no_model_pending => {
                no_model_pending = false;
                if let Ok(Some(said)) = res {
                    app.no_model = Some(said);
                }
            }
            _ = async {
                match stream_flush {
                    Some(at) => tokio::time::sleep_until(at).await,
                    None => std::future::pending::<()>().await,
                }
            } => {
                stream_flush = None;
                dirty = true;
            }
            Some((info, peers)) = meta_rx.recv() => {
                let mut changed = false;
                if app.attached.is_none() {
                    let next_name = info
                        .named
                        .clone()
                        .filter(|n| !n.is_empty())
                        .unwrap_or_else(|| info.project.clone());
                    if app.named != next_name {
                        app.named = next_name;
                        changed = true;
                    }
                }
                let next_siblings = [
                    info.siblings[0],
                    info.siblings[1],
                    casper_up.load(Ordering::Relaxed),
                ];
                if app.siblings != next_siblings {
                    app.siblings = next_siblings;
                    changed = true;
                }
                if !info.commands.is_empty() && app.commands != info.commands {
                    app.commands = info.commands;
                    changed = true;
                }
                if app.reachable != peers {
                    app.reachable = peers;
                    changed = true;
                }
                if changed {
                    dirty = true;
                }
            }
            Some(event) = event_rx.recv() => {
                let only_deltas = batch::drain_harness(event, &mut event_rx, &mut app);
                if !only_deltas || last_draw.elapsed() >= Duration::from_millis(16) {
                    dirty = true;
                    stream_flush = None;
                } else if stream_flush.is_none() {
                    stream_flush = Some(tokio::time::Instant::now() + Duration::from_millis(16));
                }
            }
            Some(Ok(first)) = terminal_events.next() => {
                let mut leave = None;
                for event in batch::drain_terminal(first, &mut terminal_events) {
                    match event {
                        Event::Key(key) => {
                            if let Some(command) = app.login_key(key) {
                                if let Some(command) = command { direct(&mut app, &command_tx, command).await; }
                                dirty = true;
                                continue;
                            }
                            app.tease.interrupt();
                            if matches!(
                                key.kind,
                                crossterm::event::KeyEventKind::Repeat
                                    | crossterm::event::KeyEventKind::Release
                            ) && crate::terminal::noticed_hold()
                            {
                                direct(
                                    &mut app,
                                    &command_tx,
                                    UiCommand::Sized {
                                        rows: None,
                                        cols: inner_of(size.0),
                                        holds: true,
                                    },
                                )
                                .await;
                            }
                            if let Some(held) = app.holding().filter(|_| !app.pane_titled("login")) {
                                let (id, detach) = (held.id.clone(), held.detach);
                                let ctrl = key.modifiers.contains(crossterm::event::KeyModifiers::CONTROL);
                                if ctrl && matches!(key.code, crossterm::event::KeyCode::Char('c' | 'd'))
                                {
                                    if key.code == crossterm::event::KeyCode::Char('c')
                                        && key.kind == crossterm::event::KeyEventKind::Press
                                    {
                                        app.unsurfaced(&id);
                                        escaped = false;
                                        direct(&mut app, &command_tx, UiCommand::Unsurface { id })
                                            .await;
                                    }
                                    continue;
                                }
                                if key.kind != crossterm::event::KeyEventKind::Release {
                                    if key.code == crossterm::event::KeyCode::Esc {
                                        if escaped {
                                            if detach {
                                                app.let_go();
                                                escaped = false;
                                                continue;
                                            }
                                            app.unsurfaced(&id);
                                            escaped = false;
                                            direct(&mut app, &command_tx, UiCommand::Unsurface { id })
                                                .await;
                                            continue;
                                        }
                                        escaped = true;
                                    } else {
                                        escaped = false;
                                    }
                                }
                                if let Some(named) = crate::keying::named(key) {
                                    debug_log(format_args!(
                                        "surface key {named} {:?}",
                                        crate::keying::held(key)
                                    ));
                                    direct(
                                        &mut app,
                                        &command_tx,
                                        UiCommand::Keyed {
                                            id,
                                            key: named,
                                            state: crate::keying::held(key),
                                        },
                                    )
                                    .await;
                                }
                                continue;
                            }
                            if key.kind == crossterm::event::KeyEventKind::Release {
                                continue;
                            }
                            if app.questioned() && !app.pane_titled("login") {
                                app.pane = None;
                            }
                            let busy = app.is_busy();
                            let page = magi_tui::pane::Pane::page(ratatui::layout::Rect {
                                x: 0,
                                y: 0,
                                width: size.0,
                                height: size.1,
                            });
                            let action = keys::handle(
                                key,
                                &mut app.editor,
                                &mut app.overlay,
                                &mut app.pane,
                                page,
                                busy,
                                &mut app.modal,
                            );
                            let accepted = !keys::recomputes(&action);
                            match action {
                                Action::Forget(value) => {
                                    app.forget_row(&value);
                                    dirty = true;
                                }
                                Action::Submit(text) if app.view_only => {
                                    app.refuse_view_only();
                                    app.editor.insert_str(&text);
                                    dirty = true;
                                }
                                Action::Submit(text) => {
                                    let saved = text.clone();
                                    tokio::task::spawn_blocking(move || crate::history::remember(&saved));
                                    let briefed = if magi_tui::trigger::named(
                                        &text,
                                        magi_tui::trigger::Trigger::Instance,
                                    )
                                    .is_empty()
                                    {
                                        String::new()
                                    } else {
                                        let mind = app.mind.clone();
                                        let prompt_text = text.clone();
                                        let proj = project.to_owned();
                                        tokio::task::spawn_blocking(move || {
                                            crate::melchior::briefing(&mind, &prompt_text, &proj)
                                        })
                                        .await
                                        .unwrap_or_default()
                                    };
                                    let aside = if app.attached.is_none() {
                                        seat.remind(briefed)
                                    } else {
                                        briefed
                                    };
                                    direct(
                                        &mut app,
                                        &command_tx,
                                        UiCommand::SubmitPrompt { text, aside, images: Vec::new() },
                                    )
                                    .await;
                                    dirty = true;
                                }
                                Action::Command(text) => {
                                    match run_command(&text, &mut app) {
                                        Control::Detach => {
                                            leave = Some(Exit::Detached);
                                            break;
                                        }
                                        Control::Stop => {
                                            if app.view_only {
                                                app.refuse_view_only();
                                            } else {
                                                let target = target_tx.borrow().clone();
                                                let _ = magi_gateway::sessions::stop(&target).await;
                                                leave = Some(Exit::Stopped);
                                                break;
                                            }
                                        }
                                        Control::Quit => {
                                            if app.view_only {
                                                leave = Some(Exit::Detached);
                                                break;
                                            }
                                            let target = target_tx.borrow().clone();
                                            let others = magi_gateway::sessions::probe(&target)
                                                .await
                                                .is_some_and(|i| i.approvers > 1);
                                            if others {
                                                leave = Some(Exit::Detached);
                                            } else {
                                                let _ = magi_gateway::sessions::stop(&target).await;
                                                leave = Some(Exit::Stopped);
                                            }
                                            break;
                                        }
                                        Control::Send(command) => {
                                            direct(&mut app, &command_tx, command).await;
                                        }
                                        Control::Continue => {}
                                    }
                                    dirty = true;
                                }
                                Action::Search | Action::Match { .. } => {}
                                Action::Interrupt => {
                                    direct(&mut app, &command_tx, UiCommand::Interrupt).await;
                                    dirty = true;
                                }
                                Action::Crew { forward } => {
                                    if walk(
                                        &mut app,
                                        forward,
                                        socket,
                                        &target_tx,
                                        &command_tx,
                                        &mut held,
                                    )
                                    .await
                                    {
                                        dirty = true;
                                    }
                                }
                                Action::Tab { forward } => {
                                    if app.picking == Some(crate::app::Picking::Model) {
                                        app.step_model_provider(forward);
                                    } else {
                                        floating::step(&mut app, &command_tx, forward).await;
                                    }
                                    dirty = true;
                                }
                                Action::ToggleAll => {
                                    app.toggle_model_locked();
                                    dirty = true;
                                }
                                Action::Attach(id) if app.pane_titled("balthasar") => {
                                    floating::weigh(&mut app, &command_tx, &id).await;
                                    dirty = true;
                                }
                                Action::Attach(id) if app.pane_titled("running") => {
                                    app.pick_running(&id);
                                    dirty = true;
                                }
                                Action::Attach(id) if app.chooses() => {
                                    if let Some(command) = app.choose_on_pane(&id) {
                                        direct(&mut app, &command_tx, command).await;
                                    }
                                    dirty = true;
                                }
                                Action::Fold { open }
                                    if app.pane_titled("model") || app.pane_titled("permission") =>
                                {
                                    floating::fold(&mut app, &command_tx, open).await;
                                    dirty = true;
                                }
                                Action::Attach(id) => {
                                    if let Some(seat) = app.attach_id(&id) {
                                        dial(&app, seat, socket, &target_tx, &command_tx, &mut held)
                                            .await;
                                    }
                                    dirty = true;
                                }
                                Action::Fold { open } => {
                                    app.fold_agent(open);
                                    dirty = true;
                                }
                                Action::Chose(value) => {
                                    let Some(command) = app.chose(value) else {
                                        dirty = true;
                                        continue;
                                    };
                                    direct(&mut app, &command_tx, command).await;
                                    dirty = true;
                                }
                                Action::Dismissed => {
                                    if let Some(crate::app::Picking::Permission { id, .. }) =
                                        app.picking.take()
                                    {
                                        direct(
                                            &mut app,
                                            &command_tx,
                                            UiCommand::Permit {
                                                id,
                                                decision: magi_proto::permit::Decision::Deny,
                                            },
                                        )
                                        .await;
                                    }
                                    dirty = true;
                                }
                                Action::ToggleDetail => {
                                    app.toggle_detail();
                                    dirty = true;
                                }
                                Action::ExternalEdit => {
                                    external_edit(&mut session, &mut app)?;
                                    size = terminal_size();
                                    dirty = true;
                                }
                                Action::Scroll(motion) => {
                                    let view = size.1.saturating_sub(ui::chrome_rows());
                                    match motion {
                                        Scroll::PageUp => app.scrollback.page_up(view),
                                        Scroll::PageDown => app.scrollback.page_down(view),
                                        Scroll::Top => app.scrollback.to_top(),
                                        Scroll::Bottom => app.scrollback.to_bottom(),
                                        Scroll::LineUp => app.scrollback.scroll_up(3),
                                        Scroll::LineDown => app.scrollback.scroll_down(3, view),
                                    }
                                    dirty = true;
                                }
                                Action::Redraw | Action::Accepted | Action::Recalled | Action::Moved => dirty = true,
                                Action::Ignore => {}
                            }
                            if !accepted
                                && !app
                                    .overlay
                                    .as_ref()
                                    .is_some_and(magi_tui::overlay::Overlay::is_picker)
                            {
                                app.refresh_completion(&list_paths);
                                if let Some(command) = app.workflow_request() {
                                    direct(&mut app, &command_tx, command).await;
                                }
                            }
                        }
                        Event::Mouse(mouse) => {
                            if app.attached.is_none() && pointing::to_surface(&app, mouse, &command_tx).await {
                                continue;
                            }
                            let view = size.1.saturating_sub(ui::chrome_rows());
                            let pointed =
                                pointing::on_the_screen(&mut app, mouse, view, size.0, &mut copied);
                            if matches!(pointed, pointing::Pointing::Nothing) {
                                continue;
                            }
                            if let pointing::Pointing::Steer(seat) = pointed {
                                dial(&app, seat, socket, &target_tx, &command_tx, &mut held).await;
                            } else if let pointing::Pointing::Ask(command) = pointed {
                                direct(&mut app, &command_tx, command).await;
                            }
                            dirty = true;
                        }
                        Event::Paste(text) => {
                            if app.login_paste(&text) { dirty = true; continue; }
                            app.editor.insert_str(&text);
                            app.refresh_completion(&list_paths);
                            if let Some(command) = app.workflow_request() {
                                direct(&mut app, &command_tx, command).await;
                            }
                            dirty = true;
                        }
                        Event::Resize(w, h) => {
                            size = (w, h);
                            direct(
                                &mut app,
                                &command_tx,
                                UiCommand::Sized { rows: None, cols: inner_of(size.0), holds: crate::terminal::reports_holds() },
                            )
                            .await;
                            dirty = true;
                        }
                        _ => {}
                    }
                }
                if let Some(out) = leave {
                    exit = out;
                    break;
                }
            }
            _ = anim_tick.tick(), if app.needs_animation() => {
                if !app.pane_titled("login") && let Some(command) = app.login_cleanup() {
                    direct(&mut app, &command_tx, command).await;
                }
                app.advance();
                let _ = app.poll_details();
                let _ = app.poll_tools();
                let _ = agent_details.pump(&mut app);
                if was_busy && !app.is_busy() {
                    app.answered();
                }
                was_busy = app.is_busy();
                app.siblings[2] = casper_up.load(Ordering::Relaxed);
                dirty = true;
            }
            _ = idle_tick.tick(), if !app.needs_animation() => {
                let mut changed = false;
                if !app.pane_titled("login") && let Some(command) = app.login_cleanup() {
                    direct(&mut app, &command_tx, command).await;
                    changed = true;
                }
                changed |= app.poll_details();
                changed |= app.poll_tools();
                changed |= agent_details.pump(&mut app);
                changed |= app.settle_prompt();
                if was_busy && !app.is_busy() {
                    app.answered();
                    changed = true;
                }
                was_busy = app.is_busy();
                let casper = casper_up.load(Ordering::Relaxed);
                if app.siblings[2] != casper {
                    app.siblings[2] = casper;
                    changed = true;
                }
                if changed {
                    dirty = true;
                }
            }
        }
    }

    meta_task.abort();
    drop(command_tx);
    tokio::task::yield_now().await;
    Ok(exit)
}

fn terminal_size() -> (u16, u16) {
    crossterm::terminal::size().unwrap_or((80, 24))
}

/// The float's inside at this terminal size, as `(rows, cols)`: all a float surface is given.
pub(super) fn float_room((width, height): (u16, u16)) -> (u16, u16) {
    let inside = magi_tui::pane::Pane::surface_inside(magi_tui::pane::Pane::area(
        ratatui::layout::Rect::new(0, 0, width, height),
    ));
    (inside.height, inside.width)
}

/// A block's inside at this terminal size, as `(rows, cols)`: the most a surface drawn in its own
/// call's block is given, a body that fits on screen under its header and above the prompt.
pub(super) fn block_room((width, height): (u16, u16)) -> (u16, u16) {
    let chrome = magi_tui::metric::footer_rows() + magi_tui::metric::prompt_min_rows() + 4;
    (
        height.saturating_sub(chrome),
        magi_tui::transcript::body_width(width),
    )
}

mod batch;
/// The socket to the session, and redialling one that dropped.
mod connecting;
mod monitoring;
use connecting::connection_loop_with;

/// Which agent the screen is pointed at, and what may be sent to one that is not ours.
mod crewing;
pub use crewing::Launch;
use crewing::{dial, direct, footer_data, walk};

/// The pointer, and which of two readers it belongs to.
mod floating;
mod pointing;

/// The colon commands. A closed list, in a file of its own.
mod commands;
use commands::{Control, run_command};

/// Handing the prompt to an editor, and what the screen says about itself.
#[path = "editing.rs"]
mod editing;
use editing::{debug_log, external_edit, inner_of};
