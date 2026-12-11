//! The per-app output change runs in a child engine process. These tests
//! drive the real child against a process that does not exist, so no app's
//! output is ever changed: Windows has nothing to keep the choice for, and
//! the child must say so (or that Windows lacks the interface) and exit.

use std::path::PathBuf;

use micchain_engine::app_output::{AppOutputError, ChildMover, Mover};

/// Process IDs are multiples of four; this one is never handed out.
const NO_PROCESS: u32 = 0xFFFF_FFFD;

fn mover() -> ChildMover {
    ChildMover {
        engine: PathBuf::from(env!("CARGO_BIN_EXE_yap-engine")),
    }
}

#[test]
fn a_process_without_sound_changes_nothing() {
    let result = mover().move_app(&[NO_PROCESS], Some("{0.0.0.00000000}.{none}"));
    assert!(
        matches!(
            result,
            Err(AppOutputError::NoSession | AppOutputError::Unavailable(_))
        ),
        "{result:?}"
    );
    let result = mover().move_app(&[NO_PROCESS], None);
    assert!(
        matches!(
            result,
            Err(AppOutputError::NoSession | AppOutputError::Unavailable(_))
        ),
        "{result:?}"
    );
}

#[test]
fn bad_arguments_fail_without_touching_windows() {
    let status = std::process::Command::new(env!("CARGO_BIN_EXE_yap-engine"))
        .args(["--app-output", "default", "not-a-pid"])
        .output()
        .unwrap();
    assert_eq!(status.status.code(), Some(2));
}

#[test]
fn a_missing_engine_is_a_failure_not_a_crash() {
    let missing = ChildMover {
        engine: PathBuf::from(r"C:\nowhere\yap-engine.exe"),
    };
    assert!(matches!(
        missing.move_app(&[NO_PROCESS], None),
        Err(AppOutputError::Failed(_))
    ));
}
