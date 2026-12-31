# The page in KDE's System Settings. It runs the `earcup` program and has no protocol code.
cmake_minimum_required(VERSION 3.22)
project(kcm_earcup VERSION 0.1.0 LANGUAGES CXX)

set(CMAKE_CXX_STANDARD 20)
set(CMAKE_CXX_STANDARD_REQUIRED ON)

find_package(ECM 6.10 REQUIRED NO_MODULE)
list(APPEND CMAKE_MODULE_PATH ${ECM_MODULE_PATH})
include(KDEInstallDirs)
include(KDECMakeSettings)
include(KDECompilerSettings NO_POLICY_SCOPE)

find_package(Qt6 6.7 REQUIRED COMPONENTS Core Qml Quick)
# 6.16 has setSupportsInstantApply.
find_package(KF6 6.16 REQUIRED COMPONENTS CoreAddons I18n KCMUtils)

add_definitions(-DTRANSLATION_DOMAIN="kcm_earcup")

kcmutils_add_qml_kcm(kcm_earcup SOURCES earcup.cpp earcup.h module.cpp)
target_link_libraries(kcm_earcup PRIVATE
    Qt6::Core
    Qt6::Qml
    Qt6::Quick
    KF6::CoreAddons
    KF6::I18n
    KF6::KCMUtilsQuick
)

if(BUILD_TESTING)
    add_subdirectory(tests)
endif()
