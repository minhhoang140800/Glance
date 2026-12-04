// BIGBIG WON (MOJHON) controllers on the 413D:2104 2.4 GHz dongle or cable: Gale Hall, Rainbow 2 / 3,
// Blitz 2 and others sharing the Zikway firmware.
// The dongle poses as a wired Xbox 360 pad, so XInput only reports "wired". The level is read from
// the configuration collection (usage page FF7A, usage 0001, 64-byte reports, no report ID) with the
// GetDevicePowerInfo request the vendor tool sends:
//   Request: A5 04 04 AD                 (A5 len cmd payload... sum, sum = 8-bit sum of the bytes before it)
//   Reply:   A5 06 04 <percent> <status> <sum>   status 01 = charging
// Protocol: https://github.com/deddroid/padtune/blob/main/docs/PROTOCOL.md (tested on Rainbow 2 Pro and
// Black Shark BH02 via the same dongle). Not yet tested on a Gale Hall.
#include "drivers.h"

void PollBigBigWon(PollContext& ctx) {
    const USHORT kVid = 0x413D, kPid = 0x2104;
    if (ctx.IsClaimed(kVid, kPid)) return;
    for (const HidColl* c : ctx.Find(kVid, kPid, [](const HidColl& c) {
             return c.page() == 0xFF7A && c.usage() == 0x0001 && c.outLen() >= 5 && c.inLen() >= 7;
         })) {
        HidDev d;
        if (!d.Open(*c)) continue;
        d.Flush();
        if (!d.Write({ 0x00, 0xA5, 0x04, 0x04, 0xAD })) continue;
        std::vector<BYTE> r;
        bool found = false;
        ULONGLONG end = GetTickCount64() + 800;
        while (!found && (LONGLONG)end - (LONGLONG)GetTickCount64() > 0) {
            if (d.Read(r, 200) < 7) continue;
            // r[0] is the (absent) report ID.
            found = r[1] == 0xA5 && r[2] == 0x06 && r[3] == 0x04 && (BYTE)(r[1] + r[2] + r[3] + r[4] + r[5]) == r[6];
        }
        if (!found || r[4] > 100) continue;
        DeviceStatus s;
        s.key = L"bigbigwon:2104";
        s.name = L"BIGBIG WON controller";
        s.kind = DeviceKind::Gamepad;
        s.via = L"2.4 GHz receiver";
        s.percent = r[4];
        s.charging = r[5] == 0x01;
        ctx.Add(s, kVid, kPid);
        break;
    }
}
