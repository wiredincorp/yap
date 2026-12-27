//! A thin way into [`yap_community::rules::answer`] for JavaScript: the caller
//! takes room with [`room`], writes its question there as UTF-8, and gives the
//! room up by asking. The answer lies at [`answer_at`] until the next question.

use std::cell::RefCell;

thread_local! {
    static ANSWER: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

/// Room for `length` bytes, to be handed to [`ask`] with the same length.
#[unsafe(no_mangle)]
pub extern "C" fn room(length: usize) -> *mut u8 {
    Box::into_raw(vec![0u8; length].into_boxed_slice()).cast()
}

/// Answers the question at `at` and returns how long the answer is.
///
/// # Safety
/// `at` and `length` are from one call of [`room`] not yet handed back.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ask(at: *mut u8, length: usize) -> usize {
    // SAFETY: as promised by the caller, this is the box `room` made.
    let question = unsafe { Box::from_raw(std::ptr::slice_from_raw_parts_mut(at, length)) };
    let answer = yap_community::rules::answer(&String::from_utf8_lossy(&question));
    ANSWER.with_borrow_mut(|kept| {
        *kept = answer.into_bytes();
        kept.len()
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn answer_at() -> *const u8 {
    ANSWER.with_borrow(|kept| kept.as_ptr())
}
