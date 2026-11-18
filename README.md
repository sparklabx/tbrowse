# tbrowse

Trình duyệt web dạng chữ trong terminal, kiểu links, nhưng chạy JS thật. Engine là Obscura (Rust + V8) được nhúng thẳng vào tbrowse: không cần tải Obscura riêng, không có tiến trình phụ. Thiết kế: `docs/design.md`.

## Chạy

1. Cài Rust (https://rustup.rs) và một trình biên dịch C (`build-essential` trên Debian/Ubuntu, Xcode CLT trên macOS, MSVC trên Windows). Máy Linux không có gcc/clang có thể dùng zig: xem `.env.example` (không bắt buộc).
2. Chạy:

```
cargo run --release -- news.ycombinator.com
cargo run --release -- ./trang.html     # file trên máy
cargo nextest run                        # test (test web thật: --run-ignored only)
```

## Phím

| Phím | Tác dụng |
|---|---|
| click chuột, Tab / Shift+Tab rồi Enter | mở link, mở/đóng mục thu gọn |
| lăn chuột, ↑ ↓ j k, PgUp PgDn Space, Home End | cuộn |
| g | nhập URL |
| ← Backspace h | quay lại (tức thì, từ cache) |
| r | vẽ lại khi thanh trạng thái báo `page updated — r` |
| Esc | huỷ trang đang tải |
| q, Ctrl+Q | thoát |

Shift+kéo chuột để bôi đen chữ.

## Giới hạn

- Bố cục không theo thiết kế của trang: không có cột cạnh nhau, thứ tự theo mã HTML.
- Chưa có form, download, ảnh, nhiều tab.
- Trang có JS lỗi trong Obscura thì vẫn lỗi.
