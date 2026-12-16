#pragma once

#include "rust/cxx.h"

#include <Standard_ErrorHandler.hxx>
#include <Standard_Failure.hxx>
#include <Standard_Version.hxx>

#include <cstdint>
#include <exception>

namespace cad::occt_shim {

enum class ShimErrorCode : std::uint8_t {
    Ok = 0,
    InvalidInput = 1,
    OcctFailure = 2,
    StdException = 3,
    UnknownCppException = 4,
    IoError = 5,
    EmptyShape = 6,
};

template <typename Status>
inline void set_status(Status& status, ShimErrorCode code, const char* message) noexcept {
    status.code = code;
    try {
        status.message = rust::String::lossy(message != nullptr ? message : "");
    } catch (...) {
        status.message = rust::String();
    }
}

template <typename Status>
inline void clear_status(Status& status) noexcept {
    status.code = ShimErrorCode::Ok;
    status.message = rust::String();
}

inline const char* occt_failure_message(const Standard_Failure& e) noexcept {
#if defined(OCC_VERSION_HEX) && OCC_VERSION_HEX >= 0x080000
    const char* msg = e.what();
    return (msg != nullptr && msg[0] != '\0') ? msg : e.ExceptionType();
#else
    const char* msg = e.GetMessageString();
    if (msg != nullptr && msg[0] != '\0') {
        return msg;
    }
    const auto& type = e.DynamicType();
    return !type.IsNull() ? type->Name() : "Standard_Failure";
#endif
}

} // namespace cad::occt_shim

#define SHIM_TRY_BEGIN \
    try {              \
        OCC_CATCH_SIGNALS

#define SHIM_TRY_END(status)                                                      \
    } catch (const Standard_Failure& e) {                                         \
        ::cad::occt_shim::set_status(                                             \
            (status),                                                             \
            ::cad::occt_shim::ShimErrorCode::OcctFailure,                         \
            ::cad::occt_shim::occt_failure_message(e));                           \
    } catch (const std::exception& e) {                                           \
        const char* msg = e.what();                                               \
        ::cad::occt_shim::set_status(                                             \
            (status),                                                             \
            ::cad::occt_shim::ShimErrorCode::StdException,                        \
            (msg != nullptr && msg[0] != '\0') ? msg : "std::exception");         \
    } catch (...) {                                                               \
        ::cad::occt_shim::set_status(                                             \
            (status),                                                             \
            ::cad::occt_shim::ShimErrorCode::UnknownCppException,                 \
            "unknown C++ exception in occt-shim");                                \
    }
