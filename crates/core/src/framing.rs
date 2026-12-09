//! Bounds for the newline-delimited panel protocol. A malformed peer closes the channel.
use std::io::{self, BufRead, Read};

/// A request is a command number, so anything larger is a broken panel, not a big request.
pub const MAX_PANEL_REQUEST_BYTES: usize = 4 * 1024;
/// A reply is a whole page snapshot; the largest page measured on a real machine stays far
/// below this bound, which only keeps a runaway writer from growing the panel's memory.
pub const MAX_PANEL_RESPONSE_BYTES: usize = 4 * 1024 * 1024;

/// Read one complete UTF-8 frame, including its newline, consuming at most `limit + 1`
/// input bytes. Empty EOF is normal; a truncated, invalid or oversized frame is not.
/// Callers must close the channel on error instead of parsing a partial frame.
pub fn read_bounded_line<R: BufRead>(reader: &mut R, out: &mut String, limit: usize) -> io::Result<usize> {
    out.clear();
    let bound = limit.checked_add(1).and_then(|n| u64::try_from(n).ok())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "invalid frame limit"))?;
    let count = reader.take(bound).read_line(out)?;
    if count > limit {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "panel frame exceeds limit"));
    }
    if count != 0 && !out.ends_with('\n') {
        return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "incomplete panel frame"));
    }
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufReader, Cursor};

    #[test]
    fn fragmented_utf8_frames_and_multiple_frames_preserve_boundaries() {
        let mut reader = BufReader::with_capacity(1, Cursor::new("Я\n{}\n".as_bytes()));
        let mut out = String::new();
        assert_eq!(read_bounded_line(&mut reader, &mut out, 3).unwrap(), 3);
        assert_eq!(out, "Я\n");
        assert_eq!(read_bounded_line(&mut reader, &mut out, 3).unwrap(), 3);
        assert_eq!(out, "{}\n");
        assert_eq!(read_bounded_line(&mut reader, &mut out, 3).unwrap(), 0);
        assert!(out.is_empty());
    }

    #[test]
    fn malformed_peer_cannot_supply_an_unbounded_or_partial_frame() {
        let mut out = String::new();
        let data = vec![b'x'; 100_000];
        let mut reader = Cursor::new(data);
        let err = read_bounded_line(&mut reader, &mut out, 64).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
        assert_eq!(reader.position(), 65);
        assert_eq!(out.len(), 65);
        assert_eq!(read_bounded_line(&mut Cursor::new(b"{}"), &mut out, 64).unwrap_err().kind(), io::ErrorKind::UnexpectedEof);
        assert_eq!(read_bounded_line(&mut Cursor::new([0xff, b'\n']), &mut out, 64).unwrap_err().kind(), io::ErrorKind::InvalidData);
        assert!(read_bounded_line(&mut Cursor::new(b"\n"), &mut out, usize::MAX).is_err());
    }

    #[test]
    fn a_frame_at_the_limit_is_accepted_and_one_byte_more_is_not() {
        let mut out = String::new();
        let exact = format!("{}\n", "a".repeat(MAX_PANEL_REQUEST_BYTES - 1));
        assert_eq!(read_bounded_line(&mut Cursor::new(exact.as_bytes()), &mut out, MAX_PANEL_REQUEST_BYTES).unwrap(), MAX_PANEL_REQUEST_BYTES);
        let over = format!("{}\n", "a".repeat(MAX_PANEL_REQUEST_BYTES));
        assert_eq!(read_bounded_line(&mut Cursor::new(over.as_bytes()), &mut out, MAX_PANEL_REQUEST_BYTES).unwrap_err().kind(), io::ErrorKind::InvalidData);
    }
}
