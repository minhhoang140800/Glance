# Báo cáo thiết kế logo Glance

## Ba phương án phác thảo

```text
A. Ô số liệu     B. Chữ G dạng khung đo     C. Mắt và điểm đọc
╭──────╮           ╱────╲                       ╱──╲
│ ━━━  │           │  ━━━                     <  ●  >
│ ━━   │           ╲────╱                       ╲──╱
╰──────╯
```

- **A. Ô số liệu.** Một thẻ bo góc chứa hai dòng ngang có chiều dài khác nhau, gợi bảng chỉ số thu nhỏ.
- **B. Chữ G dạng khung đo.** Một khung vát góc mở bên phải, với vạch đo nằm giữa hai đầu khung.
- **C. Mắt và điểm đọc.** Đường viền mắt ôm một điểm nhấn ở giữa, gợi thao tác nhìn nhanh.

Chọn **B** vì đường bao gợi chữ đầu của Glance và vạch ngang gợi việc đọc một giá trị. Ở 16 px, hình vẫn giữ được khoảng hở quanh vạch khi chuyển sang bản đơn sắc cho khay hệ thống.

## Kiểm tra

- Pillow đọc được cả tám khung ICO 32-bit RGBA với các cỡ 16, 20, 24, 32, 40, 48, 64 và 256 px. Mỗi khung có nền than chì bo góc và alpha trong suốt ở bốn góc.
- Bản 16 px có vạch đo dày 2 px, cách thân dấu 2 px phía trên, 1 px phía dưới và 4 px bên trái. Bảng xem trước thể hiện khe này ở mức phóng 8 lần trên cả hai nền.

## Tệp bàn giao

- `assets/logo.svg` và `assets/logo-wordmark.svg` chứa dấu và chữ Glance dạng vector.
- `assets/logo-mark.svg` chứa dấu vector riêng.
- `assets/glance.ico` chứa tám khung icon ứng dụng cho EXE và bộ cài.
- `assets/tray-16.png`, `assets/tray-20.png`, `assets/tray-24.png`, `assets/tray-32.png` là dấu trắng cho taskbar tối.
- `assets/tray-dark-16.png`, `assets/tray-dark-20.png`, `assets/tray-dark-24.png`, `assets/tray-dark-32.png` là dấu than chì cho taskbar sáng.
- `assets/logo-256.png` chứa dấu màu 256 px trên nền trong suốt.
- `assets/logo-preview.png` là bảng so sánh kích thước trên nền tối và sáng.
- `assets/LOGO.md` mô tả thiết kế, bảng màu và cách dùng.
- `report.md` ghi ba phương án, lý do chọn và kết quả kiểm tra.
