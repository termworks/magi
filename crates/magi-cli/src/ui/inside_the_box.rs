//! Menus and picker filters rendered inside the prompt box.

use super::*;
use ratatui::Terminal;
use ratatui::backend::TestBackend;

fn drawn() -> Vec<String> {
    let mut app = App::new();
    app.modal.open_command(&mut app.editor);
    app.editor.insert_str("mo");
    app.refresh_completion(&|_| Vec::new());
    assert!(app.overlay.is_some(), "the premise: `:mo` opens a menu");
    let footer = FooterData::default();
    let mut terminal = Terminal::new(TestBackend::new(60, 16)).expect("test terminal");
    terminal
        .draw(|frame| {
            draw(frame, &mut app, &footer);
        })
        .expect("draw");
    terminal
        .backend()
        .buffer()
        .content
        .chunks(60)
        .map(|row| row.iter().map(ratatui::buffer::Cell::symbol).collect())
        .collect()
}

#[test]
fn every_row_of_the_menu_is_between_the_sides() {
    let rows = drawn();
    let menu: Vec<&String> = rows.iter().filter(|row| row.contains(":model")).collect();
    assert!(!menu.is_empty(), "nothing was offered: {rows:#?}");
    for row in menu {
        assert!(row.starts_with('│'), "{row:?} is outside the box");
        assert!(row.trim_end().ends_with('│'), "{row:?} is outside the box");
    }
}

#[test]
fn a_rule_separates_the_text_from_what_it_opened() {
    let rows = drawn();
    let divider = rows
        .iter()
        .position(|row| row.starts_with('├'))
        .expect("a divider");
    let typed = rows
        .iter()
        .position(|row| row.contains(":mo "))
        .expect("what was typed");
    let offered = rows
        .iter()
        .position(|row| row.contains(":model"))
        .expect("what it offered");
    assert!(typed < divider && divider < offered, "{rows:#?}");
}

#[test]
fn the_box_closes_under_the_menu_rather_than_above_it() {
    let rows = drawn();
    let bottom = rows
        .iter()
        .position(|row| row.starts_with('╰'))
        .expect("the box closes");
    let offered = rows
        .iter()
        .position(|row| row.contains(":model"))
        .expect("what it offered");
    assert!(offered < bottom, "the menu fell out of the box: {rows:#?}");
}

#[test]
fn picker_filter_renders_in_the_prompt_input_row() {
    let mut app = App::new();
    app.choices = vec![magi_proto::ModelChoice {
        vision: false,
        name: "openrouter/anthropic/claude-sonnet-4.5".into(),
        provider: Some("openrouter".into()),
        display_name: None,
        context_window: 200_000,
        requirement: String::new(),
        pricing: None,
        popularity_rank: None,
        capabilities: None,
        wants_vars: Vec::new(),
        reasoning: true,
        subscription: false,
    }];
    app.open_model_picker();
    let picker = app
        .overlay
        .as_mut()
        .expect("overlay")
        .picker()
        .expect("picker");
    for ch in "clau".chars() {
        picker.push(ch);
    }
    let footer = FooterData::default();
    let mut terminal = Terminal::new(TestBackend::new(80, 16)).expect("terminal");
    terminal
        .draw(|frame| {
            draw(frame, &mut app, &footer);
        })
        .expect("draw");
    let rows: Vec<String> = terminal
        .backend()
        .buffer()
        .content
        .chunks(80)
        .map(|row| row.iter().map(ratatui::buffer::Cell::symbol).collect())
        .collect();
    let divider = rows
        .iter()
        .position(|row| row.starts_with('├'))
        .expect("divider");
    let typed = rows
        .iter()
        .position(|row| row.contains("clau "))
        .expect("filter text in prompt");
    assert!(
        typed < divider,
        "filter text should sit in prompt above divider:\n{rows:#?}"
    );
    let caret = terminal.get_cursor_position().expect("cursor");
    assert_eq!(usize::from(caret.y), typed);
    assert_eq!(caret.x, metric::gutter() + 4);
}
