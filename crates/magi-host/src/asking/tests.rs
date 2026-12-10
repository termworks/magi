use super::*;
use magi_tools::approve::Approver;

#[test]
fn monitoring_counts_local_questions_and_forwarded_approvals() {
    let pending = Pending::new();
    pending.opened(
        &ToolCallId::new("p"),
        HarnessEvent::PermissionAsked {
            cursor: Cursor::ZERO,
            id: ToolCallId::new("p"),
            tool: "read".into(),
            action: read(),
            offers: Vec::new(),
            advice: None,
        },
    );
    pending.opened(
        &ToolCallId::new("q"),
        HarnessEvent::Asked {
            cursor: Cursor::ZERO,
            id: ToolCallId::new("q"),
            tool: "choice".into(),
            question: "pick".into(),
            options: Vec::new(),
            detail: Vec::new(),
        },
    );
    assert_eq!(pending.counts(), (1, 1));
    {
        let _forwarding = Forwarding::new(&pending);
        assert_eq!(pending.counts(), (2, 1));
    }
    assert_eq!(pending.counts(), (1, 1));
    pending.cancel();
    assert_eq!(pending.counts(), (0, 0));
}

#[test]
fn cancelling_closes_permission_and_choice_waiters() {
    let pending = Pending::new();
    let event = HarnessEvent::Noticed {
        cursor: Cursor::ZERO,
        text: "test".into(),
    };
    let permission = pending
        .register(ToolCallId::new("p"), event.clone())
        .expect("register");
    let choice = pending
        .awaiting(ToolCallId::new("q"), event)
        .expect("register");
    pending.cancel();
    assert!(permission.recv().is_err());
    assert!(choice.recv().is_err());
    assert!(pending.open().is_empty());
}

#[test]
fn a_question_still_open_is_told_to_whoever_attaches_next() {
    let pending = Pending::new();
    let ask = |n: u8| HarnessEvent::Asked {
        cursor: Cursor::ZERO,
        id: ToolCallId::new(format!("q{n}")),
        tool: "read".into(),
        question: format!("question {n}"),
        options: Vec::new(),
        detail: Vec::new(),
    };
    let _first = pending
        .awaiting(ToolCallId::new("q1"), ask(1))
        .expect("registered");
    let _second = pending
        .awaiting(ToolCallId::new("q2"), ask(2))
        .expect("registered");
    assert_eq!(
        pending.open(),
        vec![ask(1), ask(2)],
        "both, in the order asked"
    );
    pending.chose(&ToolCallId::new("q1"), "yes".into());
    assert_eq!(
        pending.open(),
        vec![ask(2)],
        "an answered one is not asked again"
    );
    pending.drop_choice(&ToolCallId::new("q2"));
    assert!(pending.open().is_empty());
}

fn asker(attached: bool) -> (Arc<Pending>, Asker, Arc<Mutex<Vec<HarnessEvent>>>) {
    let pending = Arc::new(Pending::new());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let kept = Arc::clone(&seen);
    let asker = Asker::new(
        Arc::clone(&pending),
        Box::new(move |event| {
            if let Ok(mut seen) = kept.lock() {
                seen.push(event);
            }
        }),
        Box::new(|| Cursor(1)),
        Box::new(move || attached),
    );
    (pending, asker, seen)
}

fn read() -> Action {
    Action::Read {
        path: "/etc/shadow".to_owned(),
    }
}

fn run(command: &str) -> Action {
    Action::Run {
        command: command.to_owned(),
        program: command.split_whitespace().next().unwrap_or("").to_owned(),
    }
}

#[test]
fn approving_a_standing_grant_auto_settles_other_queued_asks() {
    let pending = Pending::new();
    let cd1 = run("cd /a");
    let cd2 = run("cd /b");
    let ls = run("ls /b");
    let forced = run("cd /forced");

    let rx1 = pending
        .register(
            ToolCallId::new("p1"),
            HarnessEvent::PermissionAsked {
                cursor: Cursor::ZERO,
                id: ToolCallId::new("p1"),
                tool: "shell".into(),
                action: cd1.clone(),
                offers: magi_tools::permit::Ledger::offers(&cd1),
                advice: None,
            },
        )
        .expect("p1");
    let rx2 = pending
        .register(
            ToolCallId::new("p2"),
            HarnessEvent::PermissionAsked {
                cursor: Cursor::ZERO,
                id: ToolCallId::new("p2"),
                tool: "shell".into(),
                action: cd2.clone(),
                offers: magi_tools::permit::Ledger::offers(&cd2),
                advice: None,
            },
        )
        .expect("p2");
    let rx3 = pending
        .register(
            ToolCallId::new("p3"),
            HarnessEvent::PermissionAsked {
                cursor: Cursor::ZERO,
                id: ToolCallId::new("p3"),
                tool: "shell".into(),
                action: ls.clone(),
                offers: magi_tools::permit::Ledger::offers(&ls),
                advice: None,
            },
        )
        .expect("p3");
    let rx4 = pending
        .register(
            ToolCallId::new("p4"),
            HarnessEvent::PermissionAsked {
                cursor: Cursor::ZERO,
                id: ToolCallId::new("p4"),
                tool: "shell".into(),
                action: forced,
                offers: vec![magi_proto::permit::Scope::Once],
                advice: None,
            },
        )
        .expect("p4");

    let grant = pending.answer_granting(
        &ToolCallId::new("p1"),
        Decision::Allow {
            scope: magi_proto::permit::Scope::Program {
                program: "cd".into(),
            },
            lifetime: magi_proto::permit::Lifetime::Session,
        },
    );
    assert!(grant.is_some());
    assert!(matches!(rx1.try_recv(), Ok(Decision::Allow { .. })));
    assert!(
        matches!(rx2.try_recv(), Ok(Decision::Allow { .. })),
        "queued cd ask must be auto-settled immediately"
    );
    assert!(
        rx3.try_recv().is_err(),
        "unrelated ls ask must stay waiting"
    );
    assert!(
        rx4.try_recv().is_err(),
        "forced-once ask must never be auto-settled"
    );
    let remaining: Vec<String> = pending
        .open()
        .into_iter()
        .filter_map(|e| match e {
            HarnessEvent::PermissionAsked { id, .. } => Some(id.to_string()),
            _ => None,
        })
        .collect();
    assert_eq!(remaining, vec!["p3", "p4"]);
    assert!(pending.allows(&run("cd /anywhere")));
}

#[test]
fn a_withdrawn_question_is_closed_at_once_and_the_thread_forgets_the_withdrawal() {
    let (pending, asker, seen) = asker(true);
    let asker = Arc::new(asker);
    let flag = Arc::new(AtomicBool::new(false));
    let asking = {
        let (asker, flag) = (Arc::clone(&asker), Arc::clone(&flag));
        std::thread::spawn(move || {
            let decided = withdrawable(flag, || asker.ask("read", &read()));
            (decided, withdrawn())
        })
    };
    while pending.open().is_empty() {
        std::thread::sleep(Duration::from_millis(5));
    }
    let began = std::time::Instant::now();
    flag.store(true, Ordering::SeqCst);
    let (decided, still) = asking.join().expect("join");
    assert_eq!(decided, Decision::Deny);
    assert!(began.elapsed() < Duration::from_secs(2));
    assert!(pending.open().is_empty(), "the question was left open");
    assert!(!still, "the withdrawal outlived its scope");
    assert_eq!(seen.lock().map(|seen| seen.len()).unwrap_or(0), 1);
    assert!(
        !withdrawn(),
        "another thread's withdrawal leaked onto this one"
    );
}

#[test]
fn nobody_attached_is_a_refusal_and_asks_nothing() {
    let (_, asker, seen) = asker(false);
    assert_eq!(asker.ask("read", &read()), Decision::Deny);
    assert!(
        seen.lock().expect("lock").is_empty(),
        "and it is not published"
    );
}

#[test]
fn unattended_parking_publishes_and_waits_for_late_approver() {
    let (pending, asker, seen) = asker(false);
    let asker = asker.parking(true);
    let answering = {
        let pending = Arc::clone(&pending);
        std::thread::spawn(move || {
            for _ in 0..200 {
                if let Some(HarnessEvent::PermissionAsked { id, .. }) =
                    pending.open().into_iter().next()
                {
                    pending.answer(
                        &id,
                        Decision::Allow {
                            scope: magi_proto::permit::Scope::Once,
                            lifetime: magi_proto::permit::Lifetime::Session,
                        },
                    );
                    return;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        })
    };
    let decision = asker.ask("read", &read());
    assert!(matches!(decision, Decision::Allow { .. }));
    assert_eq!(seen.lock().expect("lock").len(), 1);
    let _ = answering.join();
}

#[test]
fn a_question_is_published_with_the_widths_it_can_be_answered_at() {
    let (pending, asker, seen) = asker(true);
    let watching = Arc::clone(&seen);
    let answering = std::thread::spawn(move || {
        for _ in 0..200 {
            pending.answer(&ToolCallId::new("p0"), Decision::Deny);
            let asked = watching.lock().ok().and_then(|seen| seen.first().cloned());
            if let Some(HarnessEvent::PermissionAsked { id, .. }) = asked {
                pending.answer(
                    &id,
                    Decision::Allow {
                        scope: magi_proto::permit::Scope::Once,
                        lifetime: magi_proto::permit::Lifetime::Session,
                    },
                );
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    });
    let decision = asker.ask("read", &read());
    assert!(matches!(decision, Decision::Allow { .. }));

    let seen = seen.lock().expect("lock");
    let HarnessEvent::PermissionAsked { action, offers, .. } = seen.first().expect("published")
    else {
        panic!("wrong event");
    };
    assert_eq!(action, &read());
    assert!(offers.len() >= 2, "narrow and broad, not just yes");
    drop(seen);
    let _ = answering.join();
}

#[test]
fn an_answer_nobody_is_waiting_for_is_dropped() {
    let pending = Pending::new();
    pending.answer(&ToolCallId::new("gone"), Decision::Deny);
}
