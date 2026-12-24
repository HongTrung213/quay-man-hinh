//! Đặt âm thanh vào đúng vị trí trên trục thời gian. Windows không gửi gói nào khi không có
//! tiếng, nên phải tự chèn khoảng lặng, nếu không tiếng sẽ chạy trước hình.
//! Đơn vị là khung stereo (2 mẫu f32).

use std::collections::VecDeque;

pub const RATE: i64 = 48_000;
/// Im quá mức này thì coi là khoảng lặng.
const GAP: i64 = RATE * 30 / 1000;
/// Lệch quá mức này (do đồng hồ card âm thanh trôi) thì chỉnh lại.
const MAX_DRIFT: i64 = RATE * 100 / 1000;

#[derive(Default)]
pub struct Timeline {
    samples: VecDeque<f32>,
    produced: i64,
    last_data: i64,
}

impl Timeline {
    pub fn available(&self) -> usize {
        self.samples.len() / 2
    }

    /// `now`: số khung đáng lẽ đã trôi qua kể từ lúc bắt đầu quay.
    pub fn push(&mut self, data: &[f32], now: i64) {
        let frames = (data.len() / 2) as i64;
        let skip = (self.produced + frames - now - MAX_DRIFT).clamp(0, frames);
        self.samples.extend(&data[skip as usize * 2..]);
        self.produced += frames - skip;
        self.last_data = now;
    }

    /// Gọi sau khi đã nhận hết gói của nhịp này.
    pub fn fill_gap(&mut self, now: i64) {
        let behind = now - self.produced;
        if behind > MAX_DRIFT || (behind > 0 && now - self.last_data > GAP) {
            self.samples.extend(std::iter::repeat(0.0).take(behind as usize * 2));
            self.produced += behind;
        }
    }
}

/// Trộn các nguồn thành PCM 16 bit, dài bằng nguồn có ít dữ liệu nhất.
pub fn mix(tracks: &mut [&mut Timeline], out: &mut Vec<i16>) {
    out.clear();
    let frames = tracks.iter().map(|t| t.available()).min().unwrap_or(0);
    for _ in 0..frames * 2 {
        let sum: f32 = tracks.iter_mut().map(|t| t.samples.pop_front().unwrap_or(0.0)).sum();
        out.push((sum.clamp(-1.0, 1.0) * 32767.0) as i16);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_sound_after_silence_without_holes() {
        let mut t = Timeline::default();
        let (mut all, mut buf, mut now) = (vec![], vec![], 0);
        for k in 0..500 {
            now += 480;
            if (200..300).contains(&k) {
                t.push(&[1.0; 960], now);
            }
            t.fill_gap(now);
            mix(&mut [&mut t], &mut buf);
            all.extend_from_slice(&buf);
        }
        let first = all.iter().position(|&s| s != 0).unwrap() as i64 / 2;
        let last = all.iter().rposition(|&s| s != 0).unwrap() as i64 / 2;
        assert!((first - 96_000).abs() < 2400 && (last - 144_000).abs() < 2400, "{first}..{last}");
        assert!(all[first as usize * 2..=last as usize * 2].iter().all(|&s| s != 0));
        assert!((all.len() as i64 / 2 - now).abs() < 2400);
    }

    #[test]
    fn stays_aligned_when_clocks_drift_for_two_hours() {
        for ppm in [300e-6, -300e-6] {
            let mut t = Timeline::default();
            let (mut pos, mut total, mut buf) = (0i64, 0i64, vec![]);
            for k in 1..=720_000i64 {
                let now = k * 480;
                let device = (now as f64 * (1.0 + ppm)) as i64;
                t.push(&vec![0.0; (device - pos) as usize * 2], now);
                pos = device;
                t.fill_gap(now);
                mix(&mut [&mut t], &mut buf);
                total += buf.len() as i64 / 2;
                assert!((total - now).abs() <= 5300);
            }
        }
    }

    #[test]
    fn mixes_and_clips() {
        let (mut a, mut b, mut out) = (Timeline::default(), Timeline::default(), vec![]);
        a.push(&[0.8, 0.25], 480);
        b.push(&[0.8, 0.25, 0.1, 0.1], 480);
        mix(&mut [&mut a, &mut b], &mut out);
        assert_eq!(out, [32767, 16383]);
    }
}
