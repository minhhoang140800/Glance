// BIGBIG WON (MOJHON) controllers on the 413D:2104 2.4 GHz dongle or cable: Gale Hall, Rainbow 2 / 3,
// Blitz 2 and others sharing the Zikway firmware.
// The dongle poses as a wired Xbox 360 pad, so XInput only reports "wired". The level is read from
// the configuration collection (usage page FF7A, usage 0001, 64-byte reports, no report ID) with the
// GetDevicePowerInfo request the vendor tool sends:
//   Request: A5 04 04 AD                 (A5 len cmd payload... sum, sum = 8-bit sum of the bytes before it)
//   Reply:   A5 06 04 <percent> <status> <sum>   status 01 = charging
// HidDev::Read strips the leading 0 report ID, so the reply starts at byte 0 (also accepted at byte 1).
// Protocol: https://github.com/deddroid/padtune/blob/main/docs/PROTOCOL.md (tested on Rainbow 2 Pro and
// Black Shark BH02 via the same dongle).
#include "drivers.h"

#include <cstdio>

namespace {

const USHORT kVid = 0x413D, kPid = 0x2104;

bool IsConfig(const HidColl& c) { return c.page() == 0xFF7A && c.usage() == 0x0001 && c.outLen() >= 5; }

// Offset of a valid power-info reply in `r`, or -1.
int ReplyAt(const std::vector<BYTE>& r, int n) {
    for (int o = 0; o <= 1; o++) {
        if (n < o + 6) continue;
        const BYTE* p = r.data() + o;
        if (p[0] == 0xA5 && p[1] == 0x06 && p[2] == 0x04 && (BYTE)(p[0] + p[1] + p[2] + p[3] + p[4]) == p[5] && p[3] <= 100) return o;
    }
    return -1;
}

// Sends the request; on success fills percent / charging. `log` (optional) gets every step.
bool Query(const HidColl& c, int& percent, bool& charging, std::wstring* log) {
    auto say = [&](const std::wstring& s) { if (log) *log += s + L"\n"; };
    HidDev d;
    if (!d.Open(c)) { say(L"  open failed"); return false; }
    d.Flush();
    std::vector<BYTE> r;
    bool wrote = false;
    int n = d.WriteAndRead({ 0x00, 0xA5, 0x04, 0x04, 0xAD }, r, 400, &wrote);
    if (!wrote) {
        say(L"  WriteFile failed, trying HidD_SetOutputReport");
        n = d.SetOutputAndRead({ 0x00, 0xA5, 0x04, 0x04, 0xAD }, r, 400);
    }
    ULONGLONG end = GetTickCount64() + 800;
    for (int tries = 0; tries <= 12; tries++) {
        if (n > 0 && log) {
            std::wstring hex = L"  reply:";
            for (int i = 0; i < n && i < 16; i++) { wchar_t b[4]; swprintf(b, 4, L" %02X", r[i]); hex += b; }
            say(hex);
        }
        int o = n > 0 ? ReplyAt(r, n) : -1;
        if (o >= 0) { percent = r[o + 3]; charging = r[o + 4] == 0x01; return true; }
        if (tries == 12 || (LONGLONG)end - (LONGLONG)GetTickCount64() <= 0) break;
        n = d.Read(r, 200);
    }
    say(L"  no power-info reply");
    return false;
}

}  // namespace

void PollBigBigWon(PollContext& ctx) {
    if (ctx.IsClaimed(kVid, kPid)) return;
    for (const HidColl* c : ctx.Find(kVid, kPid, IsConfig)) {
        int percent = -1;
        bool charging = false;
        if (!Query(*c, percent, charging, nullptr)) continue;
        DeviceStatus s;
        s.key = L"bigbigwon:2104";
        s.name = L"BIGBIG WON controller";
        s.kind = DeviceKind::Gamepad;
        s.via = L"2.4 GHz receiver";
        s.percent = percent;
        s.charging = charging;
        ctx.Add(s, kVid, kPid);
        break;
    }
}

// Diagnostic text: every 413D collection and the raw replies of the power-info request.
std::wstring ProbeBigBigWon() {
    std::wstring out = L"BIGBIG WON probe (VID 413D)\n";
    int found = 0;
    for (const auto& c : EnumHid()) {
        if (c.vid != kVid) continue;
        found++;
        wchar_t line[200];
        swprintf(line, 200, L"%04X:%04X IF%d page %04X usage %04X in %u out %u feat %u\n", c.vid, c.pid, c.iface, c.page(), c.usage(), c.inLen(), c.outLen(), c.featLen());
        out += line;
        if (IsConfig(c)) {
            int percent = -1;
            bool charging = false;
            if (Query(c, percent, charging, &out)) {
                swprintf(line, 200, L"  => battery %d%%%ls\n", percent, charging ? L", charging" : L"");
                out += line;
            }
        }
    }
    if (!found) out += L"No 413D device found (dongle unplugged, or controller off: the idle dongle is 413D:2106).\n";
    return out;
}
