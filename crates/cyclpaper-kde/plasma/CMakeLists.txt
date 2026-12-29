cmake_minimum_required(VERSION 3.22)
project(cyclpaper-kde-plasma LANGUAGES CXX)

set(CMAKE_CXX_STANDARD 17)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
set(CMAKE_AUTOMOC ON)

find_package(Qt6 REQUIRED COMPONENTS Core Gui Quick Qml)
if(COMMAND qt_policy)
    qt_policy(SET QTP0001 NEW)
endif()

# Locate the Rust cdylib built by `cargo build --release -p cyclpaper-kde`.
set(CYCLPAPER_RUST_TARGET_DIR
    "${CMAKE_CURRENT_SOURCE_DIR}/../../../target/release"
    CACHE PATH "Directory containing libcyclpaper_kde.so"
)

find_library(CYCLPAPER_KDE_LIB
    NAMES cyclpaper_kde
    HINTS "${CYCLPAPER_RUST_TARGET_DIR}"
    REQUIRED
)

# Determine default QML installation directory from Qt6 if not overridden.
if(NOT DEFINED KDE_INSTALL_QMLDIR)
    execute_process(
        COMMAND qtpaths6 --query QT_INSTALL_QML
        OUTPUT_VARIABLE QT6_QML_DIR
        OUTPUT_STRIP_TRAILING_WHITESPACE
        ERROR_QUIET
    )
    if(QT6_QML_DIR)
        set(KDE_INSTALL_QMLDIR "${QT6_QML_DIR}" CACHE PATH "Qt6 QML plugin install directory")
    else()
        set(KDE_INSTALL_QMLDIR "${CMAKE_INSTALL_LIBDIR}/qt6/qml" CACHE PATH "Qt6 QML plugin install directory")
    endif()
endif()

set(QML_BUILD_OUTPUT_DIR "${CMAKE_CURRENT_BINARY_DIR}/org/cyclpaper/kde")

qt_add_qml_module(cyclpaper_kde_qml
    URI org.cyclpaper.kde
    VERSION 1.0
    OUTPUT_DIRECTORY "${QML_BUILD_OUTPUT_DIR}"
    SOURCES
        src/cyclpaper_item.h
        src/cyclpaper_item.cpp
)

target_include_directories(cyclpaper_kde_qml PRIVATE
    "${CMAKE_CURRENT_SOURCE_DIR}/../include"
    "${CMAKE_CURRENT_SOURCE_DIR}/src"
)

target_link_libraries(cyclpaper_kde_qml PRIVATE
    Qt6::Core
    Qt6::Gui
    Qt6::Quick
    Qt6::Qml
    "${CYCLPAPER_KDE_LIB}"
)

target_compile_options(cyclpaper_kde_qml PRIVATE
    -Wall -Wextra -Werror
)

# Look for libcyclpaper_kde.so right alongside the installed QML plugin.
set_target_properties(cyclpaper_kde_qml PROPERTIES
    INSTALL_RPATH "$ORIGIN"
    BUILD_WITH_INSTALL_RPATH OFF
)
set_target_properties(cyclpaper_kde_qmlplugin PROPERTIES
    INSTALL_RPATH "$ORIGIN"
    BUILD_WITH_INSTALL_RPATH OFF
)

set(QML_MODULE_INSTALL_DIR "${KDE_INSTALL_QMLDIR}/org/cyclpaper/kde")

install(TARGETS cyclpaper_kde_qml cyclpaper_kde_qmlplugin
    LIBRARY DESTINATION "${QML_MODULE_INSTALL_DIR}"
    RUNTIME DESTINATION "${QML_MODULE_INSTALL_DIR}"
)

install(FILES
    "${QML_BUILD_OUTPUT_DIR}/qmldir"
    "${QML_BUILD_OUTPUT_DIR}/cyclpaper_kde_qml.qmltypes"
    "${CYCLPAPER_KDE_LIB}"
    DESTINATION "${QML_MODULE_INSTALL_DIR}"
)

option(CYCLPAPER_BUILD_TESTS "Build Qt6 C++ unit tests for CyclpaperItem" OFF)
if(CYCLPAPER_BUILD_TESTS)
    enable_testing()
    find_package(Qt6 REQUIRED COMPONENTS Test Network)
    add_executable(test_cyclpaper_item tests/test_cyclpaper_item.cpp)
    target_include_directories(test_cyclpaper_item PRIVATE
        "${CMAKE_CURRENT_SOURCE_DIR}/../include"
        "${CMAKE_CURRENT_SOURCE_DIR}/src"
    )
    target_link_libraries(test_cyclpaper_item PRIVATE
        cyclpaper_kde_qml
        Qt6::Core
        Qt6::Gui
        Qt6::Quick
        Qt6::Qml
        Qt6::Network
        Qt6::Test
        "${CYCLPAPER_KDE_LIB}"
    )
    target_compile_options(test_cyclpaper_item PRIVATE -Wall -Wextra -Werror)
    add_test(NAME test_cyclpaper_item COMMAND test_cyclpaper_item)
    set_tests_properties(test_cyclpaper_item PROPERTIES
        ENVIRONMENT "QT_QPA_PLATFORM=offscreen"
    )
endif()
