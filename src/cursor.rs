//! Đổi ba kiểu con trỏ chuột của Windows sang ảnh BGRA có độ trong suốt.

/// `kind`: 1 = đen trắng, 2 = màu, 4 = màu có mặt nạ XOR.
pub fn to_bgra(kind: u32, w: u32, h: u32, pitch: u32, raw: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    let (w_, pitch) = (w as usize, pitch as usize);
    let rows = if kind == 1 { h as usize / 2 } else { h as usize };
    let row_bytes = if kind == 1 { w_.div_ceil(8) } else { w_ * 4 };
    if w == 0 || rows == 0 || pitch < row_bytes || raw.len() < pitch * h as usize {
        return None;
    }
    let mut out = Vec::with_capacity(w_ * rows * 4);
    for y in 0..rows {
        for x in 0..w_ {
            let px: [u8; 4] = if kind == 1 {
                let bit = |row: usize| raw[row * pitch + x / 8] >> (7 - x % 8) & 1;
                match (bit(y), bit(y + rows)) {
                    (0, 0) => [0, 0, 0, 255],
                    (0, _) => [255, 255, 255, 255],
                    (_, 0) => [0; 4],
                    // Đảo màu nền: không làm được khi ghép lớp, vẽ xám để vẫn nhìn thấy.
                    _ => [128, 128, 128, 255],
                }
            } else {
                let i = y * pitch + x * 4;
                let p = [raw[i], raw[i + 1], raw[i + 2], raw[i + 3]];
                match (kind, p[3]) {
                    (4, 0) => [p[0], p[1], p[2], 255],
                    (4, _) if p[..3] == [0, 0, 0] => [0; 4],
                    (4, _) => [128, 128, 128, 255],
                    _ => p,
                }
            };
            out.extend_from_slice(&px);
        }
    }
    Some((w, rows as u32, out))
}

#[cfg(test)]
mod tests {
    use super::to_bgra;

    #[test]
    fn converts_monochrome() {
        // 8x1: AND = 0b00110000, XOR = 0b01010000
        let (w, h, p) = to_bgra(1, 8, 2, 1, &[0b0011_0000, 0b0101_0000]).unwrap();
        assert_eq!((w, h), (8, 1));
        assert_eq!(&p[..4], [0, 0, 0, 255]);
        assert_eq!(&p[4..8], [255, 255, 255, 255]);
        assert_eq!(&p[8..12], [0, 0, 0, 0]);
        assert_eq!(&p[12..16], [128, 128, 128, 255]);
    }

    #[test]
    fn rejects_short_buffers() {
        assert!(to_bgra(2, 32, 32, 128, &[0; 100]).is_none());
    }
}
