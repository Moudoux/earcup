find_package(Qt6 REQUIRED COMPONENTS QuickWidgets Test Widgets)

add_executable(pagetest pagetest.cpp)
target_link_libraries(pagetest PRIVATE Qt6::QuickWidgets Qt6::Test Qt6::Widgets KF6::CoreAddons KF6::KCMUtils)
target_compile_definitions(pagetest PRIVATE
    PAGE="$<TARGET_FILE:kcm_earcup>"
    STATUS="${CMAKE_CURRENT_SOURCE_DIR}/status.json"
    PREVIEW="${CMAKE_CURRENT_SOURCE_DIR}/restore.json"
)
add_dependencies(pagetest kcm_earcup)

add_test(NAME pagetest COMMAND pagetest)
set_tests_properties(pagetest PROPERTIES
    TIMEOUT 60
    ENVIRONMENT "QT_QPA_PLATFORM=offscreen;QT_QUICK_BACKEND=software;QT_QUICK_CONTROLS_STYLE=org.kde.desktop;LC_ALL=C.UTF-8"
)
