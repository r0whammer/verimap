//! Demo crate for the coverage-gate fixtures.

pub fn double(x: i32) -> i32 {
    x * 2
}

pub fn clamp(x: i32) -> i32 {
    if x > 10 {
        return 10;
    }
    x
}

#[cfg(test)]
mod tests {
    #[test]
    fn doubles() {
        assert_eq!(super::double(2), 4);
    }
}
