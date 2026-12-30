// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

use core::cmp::Ordering;
use serde::Deserialize;
use tectrun_core::lifecycle::{
    Asset, Effect, Installation, JournalProgress, Operation, Plan, Recovery, Refusal, Request,
    Slot, classify,
};

#[derive(Deserialize)]
struct Cases {
    classification: Vec<Classification>,
}

#[derive(Deserialize)]
struct Classification {
    state: String,
    request: String,
    result: String,
}

#[test]
fn installation_admission() -> Result<(), toml::de::Error> {
    let cases: Cases = toml::from_str(include_str!("../../../tests/cases/lifecycle.toml"))?;
    for case in cases.classification {
        let installation = match case.state.as_str() {
            "absent" => Installation::Absent,
            "unmanaged" => Installation::Unmanaged,
            "managed" => Installation::Managed,
            "tampered" => Installation::Tampered,
            "nonregular" => Installation::NonRegularTarget,
            "unreadable" => Installation::UnreadableExecutable,
            state => panic!("unknown fixture state {state}"),
        };
        let request = match case.request.as_str() {
            "newer" => Request::Install {
                version: Ordering::Greater,
                replace_unmanaged: false,
            },
            "same" => Request::Install {
                version: Ordering::Equal,
                replace_unmanaged: false,
            },
            "older" => Request::Install {
                version: Ordering::Less,
                replace_unmanaged: false,
            },
            "replace" => Request::Install {
                version: Ordering::Greater,
                replace_unmanaged: true,
            },
            "uninstall" => Request::Uninstall,
            request => panic!("unknown fixture request {request}"),
        };
        let expected = match case.result.as_str() {
            "install" => Ok(Operation::Install),
            "update" => Ok(Operation::Update),
            "reinstall" => Ok(Operation::Reinstall),
            "select-older" => Ok(Operation::SelectOlder),
            "replace-unmanaged" => Ok(Operation::ReplaceUnmanaged),
            "uninstall" => Ok(Operation::Uninstall),
            "not-installed" => Err(Refusal::NotInstalled),
            "unmanaged" => Err(Refusal::UnmanagedExecutable),
            "ownership-changed" => Err(Refusal::OwnershipChanged),
            "nonregular" => Err(Refusal::NonRegularTarget),
            "unreadable" => Err(Refusal::UnreadableExecutable),
            result => panic!("unknown fixture result {result}"),
        };
        assert_eq!(
            classify(installation, request),
            expected,
            "{} / {}",
            case.state,
            case.request
        );
    }
    Ok(())
}

#[test]
fn undo_an_intent_even_when_done_never_reached_the_journal() {
    let Ok(plan) = Plan::new(Operation::ReplaceUnmanaged, 1) else {
        panic!("a replacement plan with one PATH edit is valid");
    };
    assert_eq!(
        plan.recovery(JournalProgress {
            completed: 1,
            pending: true,
            committed: false
        }),
        Some(Recovery::RollBack(vec![
            Effect::Move {
                asset: Asset::Executable,
                from: Slot::Active,
                to: Slot::Candidate
            },
            Effect::Move {
                asset: Asset::Executable,
                from: Slot::UnmanagedBackup,
                to: Slot::Active
            },
        ])),
    );
    assert_eq!(
        plan.recovery(JournalProgress {
            completed: 1,
            pending: false,
            committed: false
        }),
        Some(Recovery::RollBack(vec![Effect::Move {
            asset: Asset::Executable,
            from: Slot::UnmanagedBackup,
            to: Slot::Active,
        }])),
    );
    assert_eq!(
        plan.recovery(JournalProgress {
            completed: 1,
            pending: false,
            committed: true
        }),
        None,
    );
}

#[test]
fn committed_uninstall_does_not_restore_retired_state() {
    let Ok(plan) = Plan::new(Operation::Uninstall, 1) else {
        panic!("an uninstall with one PATH edit is valid");
    };
    let steps = plan.steps();
    assert_eq!(steps[0].apply, Effect::ApplyPath(0));
    assert!(steps.iter().all(|step| !matches!(
        step.apply,
        Effect::Move {
            to: Slot::Active,
            ..
        }
    )));
    assert_eq!(
        plan.recovery(JournalProgress {
            completed: steps.len(),
            pending: false,
            committed: true
        }),
        Some(Recovery::RollForward),
    );
    assert_eq!(
        plan.recovery(JournalProgress {
            completed: steps.len(),
            pending: true,
            committed: false
        }),
        None,
    );
    assert_eq!(
        plan.recovery(JournalProgress {
            completed: steps.len() - 1,
            pending: true,
            committed: true,
        }),
        None,
    );
}

#[test]
fn latest_can_never_decrease_either_installed_version() {
    use std::cmp::Ordering::{Equal, Greater, Less};
    use tectrun_core::lifecycle::{Selection, Versions};
    let versions = |product: &str, engine: &str| Versions {
        product: product
            .parse()
            .unwrap_or_else(|_| panic!("fixture product version")),
        engine: engine
            .parse()
            .unwrap_or_else(|_| panic!("fixture engine version")),
    };
    let current = versions("2.0.0", "2.0.0");
    for candidate in [versions("1.0.0", "3.0.0"), versions("3.0.0", "1.0.0")] {
        assert_eq!(
            Selection::Latest.compare(candidate, current),
            Err(Refusal::ImplicitDowngrade)
        );
        assert_eq!(Selection::Exact.compare(candidate, current), Ok(Less));
        assert_eq!(Selection::Saved.compare(candidate, current), Ok(Less));
    }
    assert_eq!(Selection::Latest.compare(current, current), Ok(Equal));
    assert_eq!(
        Selection::Latest.compare(versions("2.0.0", "3.0.0"), current),
        Ok(Greater)
    );
}
