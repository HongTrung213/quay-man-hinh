//! Chọn phần nào của các file đã ghi để ghép thành một clip. Đơn vị thời gian là 100 ns.

/// Một file đã ghi, và khoảng nó chiếm trên trục thời gian của cả lần quay.
#[derive(Clone, Debug, PartialEq)]
pub struct Part {
    pub path: String,
    pub start: i64,
    pub end: i64,
}

/// Đoạn cần lấy trong một file, tính từ đầu file đó.
#[derive(Clone, Debug, PartialEq)]
pub struct Piece {
    pub path: String,
    pub from: i64,
    pub to: i64,
}

/// Các đoạn phủ khoảng `length` kết thúc ở `end`, theo thứ tự thời gian.
pub fn pieces(parts: &[Part], end: i64, length: i64) -> Vec<Piece> {
    let from = end - length;
    parts
        .iter()
        .filter(|p| p.end > from && p.start < end && p.end > p.start)
        .map(|p| Piece { path: p.path.clone(), from: (from - p.start).max(0), to: end.min(p.end) - p.start })
        .collect()
}

/// Lấy ra các file đã quá cũ để không còn clip nào cần tới.
pub fn expired(parts: &mut Vec<Part>, now: i64, keep: i64) -> Vec<Part> {
    let n = parts.iter().take_while(|p| p.end <= now - keep).count();
    parts.drain(..n).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn part(name: &str, start: i64, end: i64) -> Part {
        Part { path: name.into(), start, end }
    }

    fn piece(name: &str, from: i64, to: i64) -> Piece {
        Piece { path: name.into(), from, to }
    }

    #[test]
    fn covers_the_last_seconds_across_files() {
        let parts = [part("a", 0, 300), part("b", 300, 310), part("c", 310, 320)];
        assert_eq!(pieces(&parts, 320, 30), [piece("a", 290, 300), piece("b", 0, 10), piece("c", 0, 10)]);
        assert_eq!(pieces(&parts, 320, 10), [piece("c", 0, 10)]);
        assert_eq!(pieces(&parts, 305, 30), [piece("a", 275, 300), piece("b", 0, 5)]);
    }

    #[test]
    fn short_recordings_give_everything_there_is() {
        assert_eq!(pieces(&[part("a", 0, 12)], 12, 30), [piece("a", 0, 12)]);
        assert_eq!(pieces(&[], 12, 30), []);
    }

    #[test]
    fn drops_only_files_no_clip_can_need() {
        let mut parts = vec![part("a", 0, 100), part("b", 100, 200), part("c", 200, 210)];
        assert_eq!(expired(&mut parts, 210, 30), [part("a", 0, 100)]);
        assert_eq!(parts.len(), 2);
        assert_eq!(pieces(&parts, 210, 30), [piece("b", 80, 100), piece("c", 0, 10)]);
    }
}
