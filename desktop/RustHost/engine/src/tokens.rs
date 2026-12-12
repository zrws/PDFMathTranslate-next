//! Decode the desktop translator's {vN} convention in a single pass.
//! Offsets refer to UTF-8 bytes. A provider may reorder formulas but it
//! must return each exactly once. Reject ambiguous output before mutation.
fn spaces(bytes: &[u8], mut i: usize) -> usize {
    while bytes.get(i).is_some_and(u8::is_ascii_whitespace) {
        i += 1;
    }
    i
}

fn parse(bytes: &[u8], rows: &mut [[u32; 3]]) -> bool {
    let mut seen = vec![false; rows.len()];
    let mut n = 0;
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] != b'{' {
            i += 1;
            continue;
        }
        let start = i;
        i += 1;
        let mut end = spaces(bytes, i);
        if !matches!(bytes.get(end), Some(b'v' | b'V')) {
            continue;
        }
        end = spaces(bytes, end + 1);
        let first = end;
        let mut id = 0usize;
        while let Some(c) = bytes.get(end).filter(|b| b.is_ascii_digit()) {
            id = id.saturating_mul(10).saturating_add(usize::from(*c - b'0'));
            end += 1;
        }
        if first == end {
            continue;
        }
        end = spaces(bytes, end);
        if bytes.get(end) != Some(&b'}') {
            continue;
        }
        if id == 0 || id > rows.len() || seen[id - 1] || bytes[first] == b'0' {
            return false;
        }
        seen[id - 1] = true;
        i = end + 1;
        rows[n] = [start as u32, i as u32, (id - 1) as u32];
        n += 1;
    }
    n == rows.len()
}

/// # Safety
/// bytes points to len valid bytes. out is a non-overlapping aligned writable
/// array of 3*count u32s. Both buffers remain live for the duration of the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn math_tokens_v1(
    bytes: *const u8,
    len: usize,
    out: *mut u32,
    count: usize,
) -> i32 {
    if bytes.is_null() || out.is_null() || len > 16 * 1024 * 1024 || !(1..=65536).contains(&count) {
        return -1;
    }
    let input = unsafe { std::slice::from_raw_parts(bytes, len) };
    let rows = unsafe { std::slice::from_raw_parts_mut(out.cast::<[u32; 3]>(), count) };
    i32::from(parse(input, rows))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn requires_exactly_the_expected_set() {
        let mut rows = [[0; 3]; 2];
        for invalid in [
            "{v1}",
            "{v1} {v1}",
            "{v1} {v2} {v3}",
            "{v0} {v2}",
            "{v01}{v2}",
            "{v1}{v184467440737095516160}",
            "{v1} plain",
        ] {
            assert!(!parse(invalid.as_bytes(), &mut rows), "{invalid}");
        }
        let text = "若{ V 2 }，则{v1}。";
        assert!(parse(text.as_bytes(), &mut rows));
        assert_eq!(rows, [[3, 10, 1], [16, 20, 0]]);
    }
}
