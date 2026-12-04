# Báo cáo tích hợp BatteryHub

## Mã được biên dịch

- BatteryHub ở commit `7a1953deeafa6214f113d00bb00c77d9d08c7b90`.
- Archive C++ có 123 object: `src/devices.cpp`, `src/hid.cpp`, 119 tệp trong
  `src/drivers/*.cpp`, `cpp/glance_shim.cpp` và `cpp/batteryhub_stubs.cpp`.
  Danh sách driver loại trừ `event_decoders.cpp`, `logitech_events.cpp` và `zebronics.cpp`.
- Hai stub là `battery_history::KeysAtStartup()` trả tập rỗng và `report::DumpExtras()`
  trả chuỗi rỗng. Driver giữ nguyên mã nguồn upstream.
- `objdump -p` xác nhận example chỉ nhập DLL hệ thống Windows, với `libstdc++` được link tĩnh.

## Kiểm tra

Git Bash bị sandbox chặn ở bước `CreateFileMapping`. Các lệnh chạy từ PowerShell với cùng cấu
hình Rust GNU và MinGW trong `scripts/env.sh`. Cargo yêu cầu cập nhật `Cargo.lock` gốc sau khi
các manifest ngoài crate thay đổi, nên kiểm tra dùng bản sao workspace trong
`target/w-battery/verification-workspace` và đặt `CARGO_TARGET_DIR` tại `target/w-battery`.
Các tệp crate dùng để build và mã nguồn BatteryHub trong bản sao khớp nội dung với bản bàn giao.

| Lệnh | Kết quả | Thời gian |
| --- | --- | --- |
| `cargo build --locked -p glance-battery --release` | Exit 0 | 45,52 giây khi biên dịch lại C++, 0,43 giây theo Cargo khi tái dùng archive |
| `cargo test --locked -p glance-battery` | 3 test qua, exit 0 | 69,36 giây khi biên dịch lại C++, 19,30 giây theo Cargo khi tái dùng archive |
| `cargo run --locked -p glance-battery --example list --release` | Exit 0 | Cargo build example trong 3,58 giây ở lượt cuối |

Một kiểm tra độc lập dùng shim C++ thật và dữ liệu giả lập đã xác nhận đủ trường theo CONTRACT,
UTF-8, escape JSON, giải phóng bộ nhớ và xử lý ngoại lệ từ cả thao tác poll lẫn shutdown.

## Output trên máy kiểm tra

Lượt trước khi loại object Zebronics chỉ được gọi bởi poller Linux:

```text
Logitech G304 Lightspeed Wireless Gaming Mouse (Mouse) | battery: 90% | charging: false | asleep: false | via: Logitech receiver
Akko 2.4G wireless Keyboard (25A7:FA19) (Mouse) | battery: unknown | charging: false | asleep: false | via:
```

Lượt cuối với mã bàn giao:

```text
Akko 2.4G wireless Keyboard (25A7:FA19) (Mouse) | battery: unknown | charging: false | asleep: false | via:
USB Receiver (046D:C53F) (Mouse) | battery: unknown | charging: false | asleep: false | via:
```

## Giới hạn đã thấy

- G304 báo 90% ở lượt đầu và vắng mặt ở các lượt cuối. BatteryHub phát hiện Akko và USB Receiver
  ở lượt cuối nhưng chưa có mức pin. Phân loại `Mouse` của Akko là giá trị từ BatteryHub.
- Chưa xác minh mức pin trên tai nghe hoặc tay cầm thật.
- Stub lịch sử khiến Glance thiếu dữ liệu từ lần chạy trước cho trường hợp receiver AULA ngủ
  mà driver cần lịch sử để điền trạng thái.
- Cargo vẫn hiện cảnh báo về dependency `windows` hiện có của crate và mục workspace dư thừa.
