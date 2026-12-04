# Báo cáo C4 — Glance 0.1.0

## Đã kiểm tra

- Build release và 4 unit test của `glance-update` đều qua trên bản sao đầy đủ của workspace trong `target/w-update`. Cargo cập nhật lockfile của bản sao để kiểm tra.
- Example `check` kết thúc bình thường và in đúng dòng dưới đây. WinHTTP dừng ở TLS trước khi nhận được phản hồi GitHub.

```text
Err("Send GitHub HTTPS request: Windows cannot access the TLS client certificate's private key (0x80072F99)")
```

- ISCC 6.7.3 báo `Successful compile (1.093 sec)` và tạo `dist/Glance-Setup-0.1.0.exe` (2.418.106 byte) từ `glance.exe` stub x64. Đã kiểm cấu trúc XML của scheduled task và đối chiếu SHA-256 với tệp `.sha256`.

```text
e2aa92d91dc384c10024d16691486542070303336ccf0056fc54f56a7dfef491  Glance-Setup-0.1.0.exe
```

## Giới hạn kiểm tra

- Git Bash báo `CreateFileMapping`, Win32 error 5, ngay khi khởi động. Phép thử đóng gói gọi ISCC trực tiếp từ PowerShell và tạo checksum tương ứng.
- Cargo ở thư mục gốc dừng với `--locked` vì lockfile cần bổ sung `windows-numerics` cho một thành viên workspace. Workflow dùng `--locked` nên cần lockfile đồng bộ trước khi có thể chạy qua bước test.
- Đã kiểm cấu trúc YAML, điều kiện tag, phiên bản và đường dẫn hai asset bằng script. Chưa chạy workflow trên GitHub, push tag hay tạo Release.
- Chưa chạy bộ cài. Chưa kiểm tra thực tế cài, cập nhật, gỡ cài, scheduled task hoặc thay đổi Print Screen. ISCC cảnh báo thao tác HKCU dưới quyền admin có thể áp dụng cho tài khoản dùng để nâng quyền.
- Chưa có `crates/glance-sensors/PAWNIO.md` và redistributable PawnIO tại thời điểm build. Khối cài PawnIO còn TODO về lệnh cài im lặng.
