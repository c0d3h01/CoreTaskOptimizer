cmake_minimum_required(VERSION 3.18.1)
project(task_optimizer LANGUAGES CXX)

if(NOT CMAKE_BUILD_TYPE)
    set(CMAKE_BUILD_TYPE Release)
endif()

set(CMAKE_CXX_STANDARD 17)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
set(CMAKE_CXX_EXTENSIONS OFF)
set(CMAKE_EXPORT_COMPILE_COMMANDS ON)

add_executable(task_optimizer src/main.cpp)

target_compile_definitions(task_optimizer PRIVATE _GNU_SOURCE)
target_compile_options(task_optimizer PRIVATE
    -Wall -Wextra -Wpedantic
    $<$<CONFIG:Release>:-O2 -flto -fno-exceptions -fno-rtti -ffunction-sections -fdata-sections>
)
target_link_options(task_optimizer PRIVATE
    # Required on devices with 16 KB memory pages; the default only from NDK r28.
    -Wl,-z,max-page-size=16384
    $<$<CONFIG:Release>:-flto -Wl,--gc-sections -Wl,--strip-all>
)
