#include "battery_history.h"
#include "report.h"

// Glance does not open BatteryHub's history database.
const std::set<std::wstring>& battery_history::KeysAtStartup() {
    static const std::set<std::wstring> keys;
    return keys;
}

// DumpHidCollections lives alongside PollAllDevices, but Glance has no support-report UI.
std::wstring report::DumpExtras() {
    return {};
}
