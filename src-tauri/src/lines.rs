//! Incremental framing for the line-oriented JSON streams used by RAI.
const MAX_LINE: usize = 4 * 1024 * 1024;

#[derive(Default)]
pub struct Lines(Vec<u8>);

impl Lines {
    // Keep only the unfinished line between reads. Never shift unconsumed bytes.
    pub fn push(&mut self, bytes: &[u8], mut visit: impl FnMut(&str) -> Result<bool, String>) -> Result<bool, String> {
        for part in bytes.split_inclusive(|&b| b == b'\n') {
            let body = part.strip_suffix(b"\n").unwrap_or(part);
            if self.0.len() + body.len() > MAX_LINE {
                return Err("Provider stream exceeded 4 MiB per line.".into());
            }
            self.0.extend_from_slice(body);
            if body.len() != part.len() {
                let line = std::str::from_utf8(&self.0).map_err(|_| "Provider sent invalid UTF-8.")?;
                let done = visit(line.trim())?;
                self.0.clear();
                if done { return Ok(true); }
            }
        }
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_unicode_and_early_stop() {
        let mut lines = Lines::default();
        let mut seen = vec![];
        let data = "data: 🌊\r\ndata: [DONE]\nignored\n".as_bytes();
        lines.push(&data[..8], |_| panic!()).unwrap();
        assert!(lines.push(&data[8..], |s| {
            seen.push(s.to_owned());
            Ok(s.ends_with("[DONE]"))
        }).unwrap());
        assert_eq!(seen, ["data: 🌊", "data: [DONE]"]);
    }

    #[test]
    fn oversized_partial_line_is_rejected() {
        let mut lines = Lines::default();
        lines.push(&vec![b'x'; MAX_LINE], |_| panic!()).unwrap();
        assert!(lines.push(b"x", |_| panic!()).is_err());
    }
}
