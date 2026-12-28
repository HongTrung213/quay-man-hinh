# Quay màn hình

App Windows quay màn hình khi chơi game, viết bằng Rust, dùng ít RAM và VRAM. Không cần cài đặt hay tải thêm gì.

![Trang Quay](anh/quay.png)

![Trang Khoảnh khắc](anh/khoanh-khac.png)

## Tải về

Tải [tai-ve/QuayManHinh.zip](tai-ve/QuayManHinh.zip), giải nén rồi mở `QuayManHinh.exe`. File chưa có chữ ký số, nên Windows có thể hiện cảnh báo SmartScreen: chọn "More info" rồi "Run anyway".

Cần Windows 10 (bản 1803 trở lên) hoặc Windows 11, và card NVIDIA có NVENC. App mới được thử trên Windows 11 với RTX 2060.

## Chức năng

- Quay hình và tiếng máy ra MP4 (H.264 hoặc HEVC), 30 hoặc 60 hình mỗi giây, có thể thêm micro.
- Game chạy 4:3 kéo giãn vẫn ra video đúng tỉ lệ màn hình.
- Nhớ sẵn: chỉ giữ phần gần nhất, bấm phím là lưu 30 giây, 60 giây hoặc 2 phút vừa rồi thành clip.
- Cắt clip ngay khi đang quay, không nén lại nên không giảm chất lượng.
- Tự bật quay hoặc nhớ sẵn khi vào Delta Force, thoát game thì tự dừng.
- Tạm dừng, chụp ảnh, tắt/bật micro, đánh dấu khoảnh khắc, tự chia file mỗi 15 hoặc 30 phút.
- Chọn app chạy nền cần tắt trước khi vào game, có gợi ý app nên giữ như Discord, Steam.
- Tự dừng khi ổ lưu video còn dưới 1 GB.

| Phím mặc định | Chức năng |
|---|---|
| Ctrl+F9 | Bắt đầu, dừng quay |
| Ctrl+F10 | Tạm dừng, quay tiếp |
| Ctrl+F11 | Chụp ảnh màn hình |
| Ctrl+F8 | Tắt, bật micro |
| Ctrl+F7 | Đánh dấu khoảnh khắc (ghi vào file .txt cạnh video) |
| Ctrl+F6 | Lưu đoạn vừa rồi thành clip |

Đổi phím ở mục Phím tắt. Trong app cũng dùng được bàn phím: Tab hoặc mũi tên để chuyển nút, Enter để bấm.

## Tài nguyên khi quay 1080p60

Đo trên desktop, Ryzen 5 3600 và RTX 2060, chưa đo trong game:

| | |
|---|---|
| RAM (cột Memory của Task Manager) | khoảng 7–11 MB khi ổn định, tối đa 62 MB khi thử chia file và lưu clip |
| Bộ nhớ cấp phát (commit) | khoảng 130 MB, phần lớn do driver NVIDIA |
| VRAM | khoảng 53 MB |

## Chưa thử

Tự bật khi vào Delta Force, clip 60 giây và 2 phút, quay trong Delta Force, chuyển độ phân giải sang 4:3 khi đang quay, thu micro, và HEVC.

## Cách hoạt động

App lấy hình bằng Desktop Duplication, thu tiếng bằng WASAPI, và nén bằng chip NVENC qua Media Foundation, đều là API có sẵn của Windows. App không chèn mã vào game, không sửa file game, và bỏ qua tiến trình game cùng anti-cheat theo tên trước khi mở bất kỳ tiến trình nào. Dù vậy, không có gì đảm bảo tuyệt đối về cách anti-cheat đánh giá một phần mềm.

| File | Việc |
|---|---|
| `src/view.rs` | Vẽ giao diện, không phụ thuộc Windows |
| `src/hotkeys.rs`, `src/settings.rs` | Phím tắt, cài đặt |
| `src/catalog.rs` | App nên tắt, nên giữ, và tiến trình không được đụng tới |
| `src/timeline.rs` | Giữ tiếng khớp hình |
| `src/replay.rs`, `src/win/clip.rs` | Chọn đoạn và ghép clip |
| `src/win/recorder.rs` | Vòng lặp quay |
| `src/win/screen.rs`, `audio.rs`, `encoder.rs` | Lấy hình, thu tiếng, nén |
| `src/win/apps.rs` | Liệt kê và đóng app chạy nền |

## Tự dựng

Trên Windows:

```
cargo build --release
```

Từ Linux (cần `gcc-mingw-w64-x86-64`):

```
rustup target add x86_64-pc-windows-gnu
cargo build --release --target x86_64-pc-windows-gnu
```

`cargo test` chạy trên Linux và cần font Open Sans (`fonts-open-sans`). Đặt `PREVIEW_DIR=<thư mục>` khi chạy test để xuất ảnh giao diện.

Quay thử và đo tài nguyên trên máy thật:

```
QuayManHinh.exe --test <thư mục> <giây> [full|replay|pauses]
```
