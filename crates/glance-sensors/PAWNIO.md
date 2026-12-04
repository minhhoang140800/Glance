# Đóng gói PawnIO cho Glance x64

| Tệp | Phiên bản và nguồn | Giấy phép và cách đóng gói |
| --- | --- | --- |
| PawnIO_setup.exe | 2.2.0, [bộ cài chính thức](https://github.com/namazso/PawnIO.Setup/releases/download/2.2.0/PawnIO_setup.exe) | Bản binary chính thức có giấy phép độc quyền, upstream cho phép phân phối lại bộ cài. Bộ cài cung cấp driver đã ký và DLL x64. [Điều khoản upstream](https://github.com/namazso/PawnIO.Modules/wiki/Using-PawnIO-Modules#licensing-considerations) |
| PawnIOLib.dll | Bản x64 đi kèm PawnIO Setup 2.2.0, [mã nguồn PawnIOLib](https://github.com/namazso/PawnIO/tree/master/PawnIOLib) | DLL thuộc bản binary chính thức do setup cài. Giấy phép mã nguồn PawnIOLib là LGPL-2.1. Dùng DLL tại thư mục cài PawnIO để setup quản lý phiên bản. [Điều khoản upstream](https://github.com/namazso/PawnIO.Modules/wiki/Using-PawnIO-Modules#licensing-considerations) |
| IntelMSR.bin | 0.2.11, lấy từ [ZIP module đã ký](https://github.com/namazso/PawnIO.Modules/releases/download/0.2.11/release_0_2_11.zip) | LGPL-2.1-or-later. Cài vào thư mục `pawnio` cạnh `glance.exe`. Kèm thông báo giấy phép và mã nguồn tương ứng theo LGPL. [Nguồn IntelMSR đúng tag](https://github.com/namazso/PawnIO.Modules/blob/0.2.11/IntelMSR.p) |
| AMDFamily17.bin | 0.2.11, lấy từ [ZIP module đã ký](https://github.com/namazso/PawnIO.Modules/releases/download/0.2.11/release_0_2_11.zip) | LGPL-2.1-or-later. Cài vào thư mục `pawnio` cạnh `glance.exe`. Kèm thông báo giấy phép và mã nguồn tương ứng theo LGPL. [Nguồn AMDFamily17 đúng tag](https://github.com/namazso/PawnIO.Modules/blob/0.2.11/AMDFamily17.p) |

Mã nguồn driver PawnIO dùng GPL-2.0-or-later với ngoại lệ cho các chương trình độc lập chỉ giao tiếp qua giao diện điều khiển thiết bị. Dùng setup chính thức để giữ nguyên chữ ký của driver. [Giấy phép driver](https://github.com/namazso/PawnIO#license)

## Cài im lặng và kiểm tra

Chạy lệnh sau với quyền quản trị trong luồng cài Glance. Mã thoát `0` báo cài thành công, `3010` báo cài thành công và cần khởi động lại. [Release PawnIO Setup](https://github.com/namazso/PawnIO.Setup/releases/tag/2.2.0), [manifest WinGet](https://github.com/microsoft/winget-pkgs/blob/master/manifests/n/namazso/PawnIO/2.2.0/namazso.PawnIO.installer.yaml)

~~~powershell
$setup = Start-Process -FilePath '.\PawnIO_setup.exe' -ArgumentList '-install', '-silent' -WindowStyle Hidden -Wait -PassThru
$setup.ExitCode
~~~

Kiểm tra dịch vụ driver và phiên bản trong Registry. `sc.exe query PawnIO` trả `1060` khi dịch vụ chưa được đăng ký. Sau khi setup thành công, kiểm tra `STATE` của dịch vụ và `PawnIOLib.dll` trong `InstallLocation`. Glance dùng `%ProgramFiles%\PawnIO` nếu thiếu giá trị `InstallLocation`. [Hướng dẫn PawnIO.Modules](https://github.com/namazso/PawnIO.Modules/wiki/Using-PawnIO-Modules)

~~~powershell
sc.exe query PawnIO
Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\PawnIO' |
    Select-Object DisplayVersion, InstallLocation
~~~

## Cách Glance đọc nhiệt độ CPU

- Glance nạp `PawnIOLib.dll` bằng đường dẫn tuyệt đối và gọi các export HRESULT `pawnio_open`, `pawnio_load`, `pawnio_execute` và `pawnio_close`. Kích thước input/output của `pawnio_execute` tính theo ô 64 bit. Glance giữ handle trong suốt vòng đời của `Sensors`. [Mã nguồn PawnIOLib](https://github.com/namazso/PawnIO/blob/master/PawnIOLib/PawnIOLib.cpp)
- Intel có package DTS dùng `IntelMSR.bin`, đọc TjMax từ `0x1A2[23:16]` và lấy nhiệt độ bằng TjMax trừ `0x1B1[22:16]`. Glance chọn giá trị cao nhất trong các package đọc được. [Intel SDM](https://cdrdv2-public.intel.com/825743/325462-sdm-vol-1-2abcd-3abcd-4.pdf#page=3523), [LibreHardwareMonitor IntelMsr](https://github.com/LibreHardwareMonitor/LibreHardwareMonitor/blob/v0.9.6/LibreHardwareMonitorLib/PawnIo/IntelMsr.cs)
- AMD Zen family `17h`, `19h`, `1Ah` dùng `AMDFamily17.bin`. Glance giữ mutex `Global\Access_PCI` khi đọc SMN `0x00059800`. Tctl dùng bước `0,125 °C` của bit `31:21` và trừ `49 °C` khi bit 19 bật. Tctl là giá trị điều khiển nhiệt AMD công bố và có thể khác Tdie tùy mẫu CPU. [Module AMD đúng tag](https://github.com/namazso/PawnIO.Modules/blob/0.2.11/AMDFamily17.p), [LibreHardwareMonitor Amd17Cpu](https://github.com/LibreHardwareMonitor/LibreHardwareMonitor/blob/v0.9.6/LibreHardwareMonitorLib/Hardware/Cpu/Amd17Cpu.cs)
- Với CPU được hỗ trợ, thiếu cài đặt driver, DLL hoặc module trả `NeedsDriver`. Khi có DLL nhưng Glance thiếu quyền quản trị, kết quả là `NeedsAdmin`. CPU không có đường đọc phù hợp trả `Unsupported`.

Bản kiểm trên máy dev chỉ xác nhận nhánh `NeedsDriver`. SHA-256 do upstream công bố nằm trong [SOURCES.txt](../../installer/redist/pawnio/SOURCES.txt). Môi trường thực thi chặn tải binary từ GitHub nên thư mục redist hiện chỉ có thông tin nguồn.
