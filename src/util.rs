//! Small shared helpers.

/// A heap-allocated fixed array filled with `value`.
pub(crate) fn boxed_array<const N: usize>(value: u8) -> Box<[u8; N]> {
    match vec![value; N].into_boxed_slice().try_into() {
        Ok(array) => array,
        Err(_) => unreachable!("a vector of exactly {N} bytes converts to a boxed array"),
    }
}

/// A heap-allocated fixed array of words filled with `value`.
pub(crate) fn boxed_words<const N: usize>(value: u16) -> Box<[u16; N]> {
    match vec![value; N].into_boxed_slice().try_into() {
        Ok(array) => array,
        Err(_) => unreachable!("a vector of exactly {N} words converts to a boxed array"),
    }
}
