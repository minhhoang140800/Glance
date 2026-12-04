#include "json_output.h"

#include <cstdlib>
#include <cstring>

namespace {

const char* GlanceKindName(DeviceKind kind) {
    switch (kind) {
        case DeviceKind::Microphone: return "microphone";
        case DeviceKind::Speaker: return "speaker";
        default: return DeviceKindName(kind);
    }
}

std::string JsonString(const std::wstring& value) {
    return "\"" + JsonEscape(WideToUtf8(value)) + "\"";
}

const char* JsonBool(bool value) {
    return value ? "true" : "false";
}

std::string GlanceDevicesToJson(const std::vector<DeviceStatus>& devices) {
    std::string json = "[";
    for (const auto& device : devices) {
        if (json.size() > 1) json += ',';
        json += "{\"key\":" + JsonString(device.key) +
                ",\"name\":" + JsonString(device.name) +
                ",\"via\":" + JsonString(device.via) +
                ",\"kind\":\"" + GlanceKindName(device.kind) + "\"" +
                ",\"percent\":" + std::to_string(device.percent) +
                ",\"levelText\":" + JsonString(device.levelText) +
                ",\"detail\":" + JsonString(device.detail) +
                ",\"charging\":" + JsonBool(device.charging) +
                ",\"full\":" + JsonBool(device.full) +
                ",\"asleep\":" + JsonBool(device.asleep) +
                ",\"connected\":" + JsonBool(device.connected) +
                ",\"graceSec\":" + std::to_string(device.graceSec) +
                ",\"unsupported\":" + JsonBool(device.unsupported) + "}";
    }
    json += ']';
    return json;
}

} // namespace

extern "C" char* glance_bh_poll_json(void) noexcept {
    try {
        const auto json = GlanceDevicesToJson(PollAllDevices());
        auto* result = static_cast<char*>(std::malloc(json.size() + 1));
        if (result) std::memcpy(result, json.c_str(), json.size() + 1);
        return result;
    } catch (...) {
        return nullptr;
    }
}

extern "C" void glance_bh_free(char* json) noexcept {
    std::free(json);
}

extern "C" void glance_bh_shutdown(void) noexcept {
    try {
        ShutdownDevices();
    } catch (...) {
        // Never let a C++ exception cross the C ABI.
    }
}

std::wstring ProbeBigBigWon();  // drivers/bigbigwon.cpp

/// Diagnostic text for gamepads the battery drivers do not read yet (UTF-8, free with glance_bh_free).
extern "C" char* glance_bh_probe(void) noexcept {
    try {
        const auto text = WideToUtf8(ProbeBigBigWon());
        auto* result = static_cast<char*>(std::malloc(text.size() + 1));
        if (result) std::memcpy(result, text.c_str(), text.size() + 1);
        return result;
    } catch (...) {
        return nullptr;
    }
}
