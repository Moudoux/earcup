// The page. What it shows is `earcup status --json`: a setting that isn't in `settings` isn't
// shown, and one that isn't in `options` can't be changed.
import QtQuick
import QtQuick.Controls as QQC2
import QtQuick.Layouts
import org.kde.kcmutils as KCM
import org.kde.kirigami as Kirigami

KCM.SimpleKCM {
    id: page

    readonly property var earcup: kcm.earcup
    readonly property var status: earcup.status
    readonly property bool isRead: status.settings !== undefined
    readonly property var equalizer: now("equalizer")

    /// A setting by its path, such as "noise_control.mode". Undefined if the headset hasn't got it.
    function now(path) {
        return path.split(".").reduce((all, key) => all?.[key], status.settings);
    }
    function has(path) {
        return now(path) !== undefined;
    }
    function options(path) {
        return path.split(".").reduce((all, key) => all?.[key], status.options);
    }
    function signed(level) {
        return level > 0 ? "+" + level : String(level);
    }

    /// Earcup's words for the values, as people read them. Others are shown as they are.
    readonly property var names: ({
        "noise cancelling, ambient sound, off": i18n("All three"),
        "noise cancelling, ambient sound": i18n("Noise cancelling and ambient sound"),
        "noise cancelling, off": i18n("Noise cancelling and off"),
        "ambient sound, off": i18n("Ambient sound and off"),
        "auto": i18n("Automatic"),
        "high": i18n("High"),
        "low": i18n("Low"),
        "short": i18n("Soon"),
        "standard": i18n("After a normal pause"),
        "long": i18n("After a long pause"),
        "when taken off": i18n("When taken off"),
        "the phone's own": i18n("The phone’s own"),
        "none": i18n("None")
    })

    actions: [
        Kirigami.Action {
            text: i18nc("@action:button", "Refresh")
            icon.name: "view-refresh-symbolic"
            enabled: !page.earcup.busy
            onTriggered: page.earcup.read()
        }
    ]

    component Heading: Kirigami.Separator {
        Kirigami.FormData.isSection: true
    }
    component Check: QQC2.CheckBox {
        required property string path
        visible: page.has(path)
        checked: page.now(path) ?? false
    }
    component Pick: QQC2.RadioButton {
        required property string path
        required property string is
        checked: page.now(path) === is
    }
    component Choice: QQC2.ComboBox {
        required property string path
        readonly property var value: page.now(path)
        /// The value it has now may be one that can't be chosen.
        readonly property var values: {
            const offered = page.options(path) ?? [];
            return offered.includes(value) || value === undefined ? offered : [value, ...offered];
        }
        /// For words that mean something else elsewhere.
        property var ownNames: ({})
        visible: page.has(path)
        model: values.map(value => ownNames[value] ?? page.names[value] ?? value)
        currentIndex: values.indexOf(value)
        implicitWidth: Kirigami.Units.gridUnit * 15
    }

    Kirigami.PlaceholderMessage {
        anchors.centerIn: parent
        width: parent.width - Kirigami.Units.gridUnit * 4
        visible: !page.isRead && !page.earcup.busy && page.earcup.errorKind !== ""
        icon.name: "audio-headphones"
        text: switch (page.earcup.errorKind) {
        case "not_connected":
            return i18n("No headphones connected");
        case "several_connected":
            return i18n("Several headphones are connected");
        case "unsupported":
            return i18n("These headphones aren’t supported");
        case "connection_lost":
            return i18n("The headphones don’t answer");
        case "not_installed":
            return i18n("The earcup program isn’t installed");
        default:
            return i18n("The settings can’t be read");
        }
        explanation: switch (page.earcup.errorKind) {
        case "not_connected":
            return i18n("Connect your Sony headphones on the Bluetooth page, then refresh.");
        case "several_connected":
            return i18n("Choose one:");
        case "not_installed":
            return i18n("This page needs it to talk to the headphones.");
        case "unreadable":
            return i18n("The earcup program gave an answer that this page doesn’t understand. They may be of different versions.");
        default:
            return page.earcup.errorMessage;
        }

        Repeater {
            model: page.earcup.devices
            QQC2.Button {
                required property string modelData
                Layout.alignment: Qt.AlignHCenter
                text: modelData
                icon.name: "audio-headphones-symbolic"
                onClicked: page.earcup.choose(modelData)
            }
        }
    }

    Kirigami.LoadingPlaceholder {
        anchors.centerIn: parent
        visible: !page.isRead && page.earcup.busy
        text: i18n("Reading the settings…")
    }

    ColumnLayout {
        visible: page.isRead
        spacing: Kirigami.Units.largeSpacing

        RowLayout {
            Layout.alignment: Qt.AlignHCenter
            Layout.topMargin: Kirigami.Units.largeSpacing
            spacing: Kirigami.Units.largeSpacing
            Kirigami.Icon {
                source: "audio-headphones"
                implicitWidth: Kirigami.Units.iconSizes.huge
                implicitHeight: Kirigami.Units.iconSizes.huge
            }
            ColumnLayout {
                spacing: 0
                Kirigami.Heading {
                    level: 2
                    text: page.status.model ?? ""
                    textFormat: Text.PlainText
                }
                QQC2.Label {
                    readonly property var battery: page.now("battery")
                    readonly property string charge: battery === undefined ? ""
                        : battery.charging ? i18n("Battery %1%, charging", battery.percent)
                        : i18n("Battery %1%", battery.percent)
                    text: [charge, page.now("codec") ?? ""].filter(part => part !== "").join(" · ")
                }
                QQC2.Label {
                    text: i18n("Firmware %1", page.status.firmware ?? "")
                    textFormat: Text.PlainText
                    font: Kirigami.Theme.smallFont
                    opacity: 0.75
                }
            }
        }

        Kirigami.FormLayout {
            Layout.fillWidth: true
            // Nothing can be changed here yet.
            enabled: false

            Heading {
                Kirigami.FormData.label: i18nc("@title:group", "Noise control")
                visible: page.has("noise_control") || page.has("noise_button")
            }
            ColumnLayout {
                Kirigami.FormData.label: i18n("Mode:")
                Kirigami.FormData.buddyFor: cancelling
                visible: page.has("noise_control")
                spacing: Kirigami.Units.smallSpacing
                Pick { id: cancelling; path: "noise_control.mode"; is: "noise cancelling"; text: i18n("Noise cancelling") }
                Pick { path: "noise_control.mode"; is: "ambient sound"; text: i18n("Ambient sound") }
                Pick { path: "noise_control.mode"; is: "off"; text: i18n("Off") }
            }
            RowLayout {
                Kirigami.FormData.label: i18n("Ambient sound level:")
                visible: page.has("noise_control")
                QQC2.Slider {
                    readonly property var range: page.options("noise_control.ambient_level")
                    from: range?.min ?? 1
                    to: range?.max ?? 20
                    stepSize: 1
                    snapMode: QQC2.Slider.SnapAlways
                    value: page.now("noise_control.ambient_level") ?? from
                    Layout.preferredWidth: Kirigami.Units.gridUnit * 13
                }
                QQC2.Label { text: page.now("noise_control.ambient_level") ?? "" }
            }
            Check { path: "noise_control.focus_on_voice"; text: i18n("Let voices through more") }
            Choice {
                Kirigami.FormData.label: i18n("The button switches between:")
                path: "noise_button"
            }

            Heading {
                Kirigami.FormData.label: i18nc("@title:group", "Equaliser")
                visible: page.has("equalizer")
            }
            Choice {
                Kirigami.FormData.label: i18n("Preset:")
                path: "equalizer.preset"
            }
            RowLayout {
                visible: page.has("equalizer")
                spacing: 0
                Repeater {
                    model: {
                        const bass = page.equalizer?.clear_bass;
                        const range = page.options("equalizer.clear_bass");
                        const first = bass === undefined ? []
                            : [{name: i18n("Clear Bass"), level: bass, range: range}];
                        const ranges = page.options("equalizer.bands") ?? [];
                        return first.concat((page.equalizer?.bands ?? []).map(band => ({
                            name: band.hz < 1000 ? i18n("%1 Hz", band.hz) : i18n("%1 kHz", band.hz / 1000),
                            level: band.level,
                            range: ranges.find(range => range.hz === band.hz)
                        })));
                    }
                    ColumnLayout {
                        id: band
                        required property var modelData
                        Layout.preferredWidth: Kirigami.Units.gridUnit * 4
                        QQC2.Label {
                            Layout.alignment: Qt.AlignHCenter
                            text: page.signed(band.modelData.level)
                        }
                        QQC2.Slider {
                            Layout.alignment: Qt.AlignHCenter
                            Layout.preferredHeight: Kirigami.Units.gridUnit * 7
                            orientation: Qt.Vertical
                            from: band.modelData.range?.min ?? -10
                            to: band.modelData.range?.max ?? 10
                            stepSize: 1
                            snapMode: QQC2.Slider.SnapAlways
                            value: band.modelData.level
                            Accessible.name: band.modelData.name
                        }
                        QQC2.Label {
                            Layout.alignment: Qt.AlignHCenter
                            text: band.modelData.name
                            font: Kirigami.Theme.smallFont
                        }
                    }
                }
            }

            Heading {
                Kirigami.FormData.label: i18nc("@title:group", "Sound")
                visible: page.has("dsee") || page.has("connection_priority")
            }
            Check { path: "dsee"; text: i18n("Improve compressed music (DSEE)") }
            ColumnLayout {
                Kirigami.FormData.label: i18n("On a poor connection, prefer:")
                Kirigami.FormData.buddyFor: quality
                visible: page.has("connection_priority")
                spacing: Kirigami.Units.smallSpacing
                Pick { id: quality; path: "connection_priority"; is: "sound quality"; text: i18n("Sound quality") }
                Pick { path: "connection_priority"; is: "stable connection"; text: i18n("Stable connection") }
            }

            Heading {
                Kirigami.FormData.label: i18nc("@title:group", "Speak-to-Chat")
                visible: page.has("speak_to_chat")
            }
            Check { path: "speak_to_chat.on"; text: i18n("Pause the music when you start talking") }
            Choice {
                Kirigami.FormData.label: i18n("Sensitivity:")
                path: "speak_to_chat.sensitivity"
            }
            Choice {
                Kirigami.FormData.label: i18n("Music comes back:")
                path: "speak_to_chat.timeout"
                ownNames: ({"never": i18n("Never by itself")})
            }

            Heading {
                Kirigami.FormData.label: i18nc("@title:group", "Controls")
                visible: page.has("touch_panel") || page.has("voice_assistant") || page.has("voice_guidance")
            }
            Check { path: "touch_panel"; text: i18n("Touch controls on the ear cup") }
            Choice {
                Kirigami.FormData.label: i18n("Voice assistant:")
                path: "voice_assistant"
            }
            Check { path: "voice_guidance"; text: i18n("Spoken messages") }

            Heading {
                Kirigami.FormData.label: i18nc("@title:group", "Power and connection")
                visible: page.has("pause_when_removed") || page.has("auto_power_off") || page.has("multipoint")
            }
            Check { path: "pause_when_removed"; text: i18n("Pause the music when you take them off") }
            Choice {
                Kirigami.FormData.label: i18n("Switch off:")
                path: "auto_power_off"
                ownNames: ({"never": i18n("Never")})
            }
            Check { path: "multipoint"; text: i18n("Stay connected to two devices at once") }
        }
    }
}
