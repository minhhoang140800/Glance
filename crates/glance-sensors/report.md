# Báo cáo kiểm thử glance-sensors

Máy dev chạy Windows 11 x64 build 26200.9445, Intel Core i5-12400F và NVIDIA GeForce GTX 1650.

## Đường đọc đã chạy

| Đường đọc | Kết quả trên máy dev |
| --- | --- |
| PDH `% Processor Utility` | Đọc được `45.9992%` trong lần kiểm riêng. Chưa đối chiếu trực tiếp với giao diện Task Manager. |
| `GetSystemTimes` | Đọc được `27.545692%` trong lần kiểm riêng. Giá trị đo mức bận nên có thể khác PDH. |
| `GlobalMemoryStatusEx` và `GetPhysicallyInstalledSystemMemory` | Đọc được RAM khả dụng cho Windows là `17005813760` byte tổng, RAM lắp là `17179869184` byte và RAM đã dùng theo từng mẫu bên dưới. |
| DXGI và D3DKMT | Chọn GTX 1650 qua LUID. Đường D3DKMT trả `42.8 °C` khi kiểm riêng và có số đo ở cả năm mẫu release. |
| NVML | Kiểm riêng trên cùng GTX 1650, nhận `42.0 °C`. `objdump` xác nhận executable mẫu nạp DLL NVIDIA động. |
| AMD ADL | Đã biên dịch các đường Overdrive N, 6 và 5. Chưa chạy trên GPU AMD. |
| PawnIO Intel và AMD | Mẫu trả `NeedsDriver`. `sc.exe query PawnIO` trả `1060`. Chưa chạy đọc MSR/SMN qua driver, nhánh `NeedsAdmin` với driver đã cài hoặc ghim luồng trên máy nhiều socket Intel. |

## Build và output mẫu

Build release, 6 unit test, 2 bài kiểm phần cứng chạy riêng và chương trình mẫu đều thành công. Git Bash gặp lỗi `CreateFileMapping` (Win32 5) trong sandbox, nên dùng PowerShell với cùng Rust GNU, MinGW, `RUSTFLAGS` và tệp specs có SHA-256 trùng bản trong repo. Cả ba lệnh Cargo dùng `CARGO_TARGET_DIR=target/w-sensors` và giữ nguyên target mặc định của toolchain.

Cargo workspace gốc với `--locked` yêu cầu cập nhật `Cargo.lock` khi giải dependency của workspace. Các lượt kiểm chạy qua manifest tạm trong `target/w-sensors/verify`, trỏ thẳng tới mã nguồn và example của crate, dùng `windows` 0.101.0 và profile gốc. Chưa xác nhận build từ manifest gốc với lockfile hiện tại.

~~~text
1: CPU 35.68% | RAM 9648459776 / 17005813760 bytes, installed 17179869184 bytes | CPU temp n/a (NeedsDriver) | GPU temp 42.80 C (Ok)
2: CPU 32.57% | RAM 9767485440 / 17005813760 bytes, installed 17179869184 bytes | CPU temp n/a (NeedsDriver) | GPU temp 42.70 C (Ok)
3: CPU 34.94% | RAM 9931431936 / 17005813760 bytes, installed 17179869184 bytes | CPU temp n/a (NeedsDriver) | GPU temp 42.60 C (Ok)
4: CPU 30.33% | RAM 10014044160 / 17005813760 bytes, installed 17179869184 bytes | CPU temp n/a (NeedsDriver) | GPU temp 42.80 C (Ok)
5: CPU 25.35% | RAM 10056273920 / 17005813760 bytes, installed 17179869184 bytes | CPU temp n/a (NeedsDriver) | GPU temp 42.80 C (Ok)
~~~

## Đóng gói và việc còn lại

- Bộ cài cần PawnIO Setup 2.2.0 để cài driver đã ký và `PawnIOLib.dll`. Đặt hai module đã ký `IntelMSR.bin` và `AMDFamily17.bin` từ PawnIO.Modules 0.2.11 trong thư mục `pawnio` cạnh executable. Chi tiết lệnh silent, giấy phép và đường dẫn trong [PAWNIO.md](PAWNIO.md).
- Proxy trong môi trường thực thi từ chối kết nối tới GitHub. [SOURCES.txt](../../installer/redist/pawnio/SOURCES.txt) lưu URL và SHA-256 do upstream công bố. Các binary chưa có trong redist.
- Cần xác nhận nhiệt độ CPU trên máy đã có PawnIO và GPU AMD trên máy tương ứng. Đường SMN hiện lấy Tctl từ PCI root của module. Khi PDH lỗi trên máy hơn 64 luồng logic, kết quả `GetSystemTimes` chỉ đại diện cho processor group của luồng đọc. [Giới hạn GetSystemTimes](https://learn.microsoft.com/en-us/windows/win32/api/processthreadsapi/nf-processthreadsapi-getsystemtimes)
