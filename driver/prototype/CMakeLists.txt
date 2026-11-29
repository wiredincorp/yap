cmake_minimum_required(VERSION 3.20)
project(yap_audio_bridge_prototype VERSION 0.1.0 LANGUAGES CXX)

# User-mode behavioral model only. No WDK, driver installation, or app build.
enable_testing()
add_executable(yap_bridge_tests bridge_tests.cpp)
target_compile_features(yap_bridge_tests PRIVATE cxx_std_20)
if(MSVC)
    target_compile_options(yap_bridge_tests PRIVATE /W4 /WX /permissive-)
else()
    target_compile_options(yap_bridge_tests PRIVATE -Wall -Wextra -Wpedantic -Werror)
endif()
add_test(NAME yap_bridge_tests COMMAND yap_bridge_tests)
