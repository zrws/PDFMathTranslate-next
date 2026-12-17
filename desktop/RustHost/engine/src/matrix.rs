#[path = "matrix_core.rs"]
mod matrix_core;
use matrix_core::matrix;

/// # Safety
/// data points to n complete rows of three aligned f32s (normalized x, y,
/// category). The caller owns the read-only array for the entire call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn math_matrix_v1(data: *const f32, n: usize) -> i32 {
    if data.is_null() || !(10..=100000).contains(&n) {
        return 0;
    }
    i32::from(matrix(unsafe {
        std::slice::from_raw_parts(data.cast::<[f32; 3]>(), n)
    }))
}
