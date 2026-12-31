// The page. What it shows is `earcup status --json`: a setting that isn't in `settings` isn't
// shown, and one that isn't in `options` can't be changed. What the user picks goes to
// `earcup.change`, and is only sent with Apply. Restoring a backup asks first, in a dialog.
import QtCore
import QtQuick
import QtQuick.Controls as QQC2
import QtQuick.Dialogs
import QtQuick.Layouts
import org.kde.kcmutils as KCM
import org.kde.kirigami as Kirigami

KCM.SimpleKCM {
    id: page

    readonly property var earcup: kcm.earcup
    readonly property var status: earcup.status
    readonly property bool isRead: status.settings !== undefined
    readonly property var changes: earcup.changes
    readonly property var equalizer: now("equalizer")
    readonly property bool isAmbient: wanted("noise_control.mode") === "ambient sound"
    /// The headset only tells the levels of the preset in use.
    readonly property bool isOtherPreset: "equalizer.preset" in changes
    readonly property bool hasLevels: (options("equalizer.presets_with_levels") ?? []).includes(wanted("equalizer.preset"))

    /// A setting as it was read, by its path, such as "noise_control.mode". Undefined if the headset
    /// hasn't got it.
    function now(path) {
        return path.split(".").reduce((all, key) => all?.[key], status.settings);
    }
    /// The same, as the user wants it.
    function wanted(path) {
        return path in changes ? changes[path] : now(path);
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

    /// What the settings are called in messages.
    readonly property var labels: ({
        "noise_control": i18n("Noise control"),
        "noise_button": i18n("The noise control button"),
        "equalizer": i18n("The equaliser"),
        "dsee": i18n("DSEE"),
        "connection_priority": i18n("Sound quality or stable connection"),
        "speak_to_chat": i18n("Speak-to-Chat"),
        "touch_panel": i18n("Touch controls"),
        "voice_assistant": i18n("The voice assistant"),
        "voice_guidance": i18n("Spoken messages"),
        "pause_when_removed": i18n("Pausing when you take them off"),
        "auto_power_off": i18n("Switching off"),
        "multipoint": i18n("Two devices at once")
    })

    function warnings() {
        const list = [];
        if ("multipoint" in changes) {
            list.push(i18n("The headphones drop all their Bluetooth connections to change whether they stay connected to two devices. They come back by themselves after a few seconds."));
        }
        if ("connection_priority" in changes) {
            list.push(i18n("Changing what to prefer on a poor connection interrupts the sound and changes the codec."));
        }
        if (changes["touch_panel"] === false && now("voice_assistant") !== "none") {
            list.push(i18n("Switching the touch controls off also sets the voice assistant to none. Switching them on again doesn’t bring it back."));
        }
        return list;
    }

    function errorTitle(kind) {
        switch (kind) {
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
    }
    /// The messages below are rich text.
    function plain(text) {
        return text.replace(/&/g, "&amp;").replace(/</g, "&lt;");
    }
    function whyNot(entry) {
        const label = labels[entry.setting] ?? plain(entry.setting);
        switch (entry.error.kind) {
        case "not_kept":
            return i18n("%1: the headphones didn’t keep the change.", label);
        case "question":
            return i18n("%1: the headphones asked something that earcup doesn’t say yes to.", label);
        case "unsure":
            return i18n("%1: the headphones stopped answering, so the change may or may not have been made.", label);
        default:
            return i18n("%1: the change failed. %2", label, plain(entry.error.message));
        }
    }
    function whyNothing(outcome) {
        const error = outcome.error;
        const isChange = outcome.task === "apply" || outcome.task === "restore";
        if (error.kind === "unreadable") {
            return isChange
                ? i18n("The earcup program stopped, or gave an answer that this page doesn’t understand. Some changes may have been made.")
                : i18n("The earcup program stopped, or gave an answer that this page doesn’t understand.");
        }
        // Restoring can also fail after some changes, and then the message says so.
        if (outcome.task === "restore" && !error.message.startsWith("nothing changed: ")) {
            return i18n("Restoring wasn’t finished: %1", plain(error.message));
        }
        const known = ["not_connected", "connection_lost"].includes(error.kind);
        const reason = known ? errorTitle(error.kind) + "." : plain(error.message.replace(/^(nothing changed|no backup made): /, ""));
        switch (outcome.task) {
        case "backup":
            return i18n("No backup was made. %1", reason);
        case "compare":
            return i18n("The backup can’t be compared. %1", reason);
        default:
            return i18n("Nothing was changed. %1", reason);
        }
    }
    /// What went wrong with the last changes, a line for each. Empty if nothing did.
    function problems(outcome) {
        if (outcome.error) {
            return [whyNothing(outcome)];
        }
        const list = (outcome.failed ?? []).map(whyNot);
        const left = (outcome.not_tried ?? []).map(entry => labels[entry.setting] ?? plain(entry.setting));
        if (left.length > 0) {
            // Speak-to-Chat can be in there twice.
            const names = left.filter((name, i) => left.indexOf(name) === i).join(", ");
            list.push(i18n("Not tried, because the connection was lost: %1.", names));
        }
        if (list.length > 0 && (outcome.applied ?? outcome.restored).length > 0) {
            list.push(i18n("The other changes were made."));
        }
        return list;
    }
    /// What to say if nothing went wrong. Applied changes can be seen on the page.
    function success(outcome) {
        switch (outcome.task) {
        case "backup":
            return i18n("Saved a backup: %1", plain(outcome.file));
        case "restore":
            const left = outcome.differences.map(entry => plain(entry.setting));
            return left.length === 0 ? i18n("All settings are as in the backup.")
                : i18n("Restored, except for what earcup can’t set. Still different: %1.", left.join(", "));
        default:
            return "";
        }
    }

    header: ColumnLayout {
        spacing: 0
        // Its close button sets `visible`, so that can't be a binding.
        Kirigami.InlineMessage {
            id: message
            Layout.fillWidth: true
            position: Kirigami.InlineMessage.Position.Header
            showCloseButton: true
            Connections {
                target: page.earcup
                function onOutcomeChanged() {
                    const problems = page.problems(page.earcup.outcome);
                    const text = problems.length > 0 ? problems.join("<br>") : page.success(page.earcup.outcome);
                    if (text !== "") {
                        message.type = problems.length > 0 ? Kirigami.MessageType.Error : Kirigami.MessageType.Positive;
                        message.text = text;
                    }
                    message.visible = text !== "";
                }
            }
        }
        Kirigami.InlineMessage {
            Layout.fillWidth: true
            position: Kirigami.InlineMessage.Position.Header
            type: Kirigami.MessageType.Warning
            visible: page.isRead && !page.earcup.busy && page.warnings().length > 0
            text: page.warnings().join("<br>")
        }
    }

    actions: [
        Kirigami.Action {
            text: i18nc("@action:button", "Refresh")
            icon.name: "view-refresh-symbolic"
            enabled: !page.earcup.busy
            onTriggered: page.earcup.read()
        },
        Kirigami.Action {
            text: i18nc("@action:button", "Back Up")
            icon.name: "document-save-symbolic"
            enabled: page.isRead && !page.earcup.busy
            onTriggered: page.earcup.backUp()
        },
        Kirigami.Action {
            text: i18nc("@action:button", "Restore…")
            icon.name: "document-revert-symbolic"
            enabled: page.isRead && !page.earcup.busy
            onTriggered: page.earcup.compare()
        }
    ]

    Connections {
        target: page.earcup
        function onComparisonChanged() {
            if (Object.keys(page.earcup.comparison).length > 0) {
                dialog.open();
            }
        }
    }

    FileDialog {
        id: files
        title: i18nc("@title:window", "Choose a Backup")
        nameFilters: [i18n("Backups (*.json)"), i18n("All files (*)")]
        // Where earcup keeps them, and in `before-restore` what was there before a restore.
        currentFolder: StandardPaths.writableLocation(StandardPaths.GenericStateLocation) + "/earcup/backups"
        onAccepted: page.earcup.compare(selectedFile)
    }

    Kirigami.PromptDialog {
        id: dialog

        readonly property var comparison: page.earcup.comparison
        readonly property var error: comparison.error
        readonly property var differing: comparison.changes ?? []
        readonly property var skipped: comparison.skipped ?? []
        readonly property bool isOtherFirmware: comparison.firmware !== undefined && comparison.firmware !== page.status.firmware

        function why() {
            switch (error.kind) {
            case "no_backup":
                return i18n("Make one with Back Up, or choose a file.");
            case "not_local":
                return i18n("The file has to be on this computer.");
            case "unreadable":
                return i18n("The earcup program stopped, or gave an answer that this page doesn’t understand.");
            default:
                return error.message;
            }
        }
        function made() {
            const date = new Date(comparison.created);
            return i18nc("model, date, time", "%1, %2, %3", page.status.model ?? "",
                date.toLocaleDateString(Qt.locale(), Locale.LongFormat), date.toLocaleTimeString(Qt.locale(), Locale.ShortFormat));
        }

        title: error?.kind === "no_backup" ? i18n("There is no backup of these headphones yet")
            : error ? i18n("This backup can’t be restored")
            : differing.length > 0 ? i18n("Restore this backup?") : i18n("There is nothing to restore")
        subtitle: error || comparison.created === undefined ? "" : made()
        preferredWidth: Kirigami.Units.gridUnit * 26
        // The levels of the equaliser make a long line.
        maximumWidth: Kirigami.Units.gridUnit * 32
        standardButtons: Kirigami.Dialog.NoButton
        customFooterActions: [
            Kirigami.Action {
                text: i18nc("@action:button", "Other File…")
                icon.name: "document-open-symbolic"
                onTriggered: {
                    dialog.close();
                    files.open();
                }
            },
            Kirigami.Action {
                text: i18nc("@action:button", "Restore")
                icon.name: "document-revert-symbolic"
                visible: dialog.differing.length > 0
                onTriggered: {
                    dialog.close();
                    page.earcup.restore();
                }
            },
            Kirigami.Action {
                text: dialog.differing.length > 0 ? i18nc("@action:button", "Cancel") : i18nc("@action:button", "Close")
                icon.name: dialog.differing.length > 0 ? "dialog-cancel-symbolic" : "dialog-close-symbolic"
                onTriggered: dialog.close()
            }
        ]

        /// A setting in each row, in earcup's words.
        component Rows: GridLayout {
            id: rows
            required property var entries
            columns: 2
            columnSpacing: Kirigami.Units.largeSpacing
            Repeater {
                model: [].concat(...rows.entries)
                QQC2.Label {
                    required property string modelData
                    required property int index
                    Layout.alignment: Qt.AlignTop
                    Layout.fillWidth: index % 2 === 1
                    text: modelData
                    textFormat: Text.PlainText
                    wrapMode: index % 2 === 1 ? Text.WordWrap : Text.NoWrap
                }
            }
        }

        ColumnLayout {
            spacing: Kirigami.Units.smallSpacing
            QQC2.Label {
                Layout.fillWidth: true
                visible: text !== ""
                text: dialog.error ? dialog.why()
                    : dialog.differing.length + dialog.skipped.length === 0 ? i18n("The headphones already have these settings.") : ""
                textFormat: Text.PlainText
                wrapMode: Text.Wrap
            }
            QQC2.Label {
                visible: dialog.differing.length > 0
                text: i18n("These settings change:")
                font.bold: true
            }
            Rows {
                visible: dialog.differing.length > 0
                entries: dialog.differing.map(entry => [entry.setting, entry.before + " → " + entry.backup])
            }
            QQC2.Label {
                visible: dialog.skipped.length > 0
                text: i18n("These differ, but can’t be restored:")
                font.bold: true
            }
            Rows {
                visible: dialog.skipped.length > 0
                entries: dialog.skipped.map(entry => [entry.setting, entry.reason])
            }
            Kirigami.InlineMessage {
                Layout.fillWidth: true
                type: Kirigami.MessageType.Warning
                visible: text !== ""
                text: [
                    dialog.comparison.drops_connections ? i18n("The headphones drop all their Bluetooth connections for a few seconds.") : "",
                    dialog.comparison.changes_codec ? i18n("This interrupts the sound and changes the codec.") : "",
                    dialog.isOtherFirmware ? i18n("The backup is from firmware %1, and the headphones have %2 now.", page.plain(dialog.comparison.firmware ?? ""), page.plain(page.status.firmware ?? "")) : "",
                    dialog.differing.length > 0 && Object.keys(page.changes).length > 0 ? i18n("What you changed on the page and didn’t apply is dropped.") : ""
                ].filter(line => line !== "").join("<br>")
            }
            QQC2.Label {
                Layout.fillWidth: true
                visible: dialog.differing.length > 0
                text: i18n("The settings of now are saved first, so this can be undone.")
                wrapMode: Text.WordWrap
            }
        }
    }

    component Heading: Kirigami.Separator {
        Kirigami.FormData.isSection: true
    }
    component Check: QQC2.CheckBox {
        required property string path
        visible: page.has(path)
        enabled: page.options(path) !== undefined
        checked: page.wanted(path) ?? false
        onToggled: page.earcup.change(path, checked)
    }
    component Pick: QQC2.RadioButton {
        required property string path
        required property string is
        enabled: page.options(path)?.includes(is) ?? false
        checked: page.wanted(path) === is
        onToggled: page.earcup.change(path, is)
    }
    component Choice: QQC2.ComboBox {
        required property string path
        /// The value it has now may be one that can't be chosen.
        readonly property var values: {
            const now = page.now(path);
            const offered = page.options(path) ?? [];
            return offered.includes(now) || now === undefined ? offered : [now, ...offered];
        }
        /// For words that mean something else elsewhere.
        property var ownNames: ({})
        visible: page.has(path)
        enabled: page.options(path) !== undefined
        model: values.map(value => ownNames[value] ?? page.names[value] ?? value)
        currentIndex: values.indexOf(page.wanted(path))
        onActivated: index => page.earcup.change(path, values[index])
        implicitWidth: Kirigami.Units.gridUnit * 15
    }
    component Hint: QQC2.Label {
        Layout.fillWidth: true
        Layout.maximumWidth: Kirigami.Units.gridUnit * 22
        wrapMode: Text.WordWrap
        font: Kirigami.Theme.smallFont
        opacity: 0.75
    }

    Kirigami.PlaceholderMessage {
        anchors.centerIn: parent
        width: parent.width - Kirigami.Units.gridUnit * 4
        visible: !page.isRead && !page.earcup.busy && page.earcup.errorKind !== ""
        icon.name: "audio-headphones"
        text: page.errorTitle(page.earcup.errorKind)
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
            QQC2.BusyIndicator { visible: page.earcup.busy }
            QQC2.Label {
                visible: page.earcup.busy
                text: switch (page.earcup.task) {
                case "apply":
                    return i18n("Applying…");
                case "backup":
                    return i18n("Backing up…");
                case "compare":
                    return i18n("Comparing…");
                case "restore":
                    return i18n("Restoring…");
                default:
                    return i18n("Reading…");
                }
            }
        }

        Kirigami.FormLayout {
            Layout.fillWidth: true
            enabled: !page.earcup.busy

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
                enabled: page.isAmbient && page.options("noise_control.ambient_level") !== undefined
                QQC2.Slider {
                    readonly property var range: page.options("noise_control.ambient_level")
                    from: range?.min ?? 1
                    to: range?.max ?? 20
                    stepSize: 1
                    snapMode: QQC2.Slider.SnapAlways
                    value: page.wanted("noise_control.ambient_level") ?? from
                    onMoved: page.earcup.change("noise_control.ambient_level", Math.round(value))
                    Layout.preferredWidth: Kirigami.Units.gridUnit * 13
                }
                QQC2.Label { text: page.wanted("noise_control.ambient_level") ?? "" }
            }
            Check {
                path: "noise_control.focus_on_voice"
                enabled: page.isAmbient && page.options(path) !== undefined
                text: i18n("Let voices through more")
            }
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
                enabled: page.hasLevels && !page.isOtherPreset
                spacing: 0
                Repeater {
                    model: {
                        const bass = page.equalizer?.clear_bass;
                        const range = page.options("equalizer.clear_bass");
                        const first = bass === undefined ? []
                            : [{name: i18n("Clear Bass"), path: "equalizer.clear_bass", level: bass, range: range}];
                        const ranges = page.options("equalizer.bands") ?? [];
                        return first.concat((page.equalizer?.bands ?? []).map(band => ({
                            name: band.hz < 1000 ? i18n("%1 Hz", band.hz) : i18n("%1 kHz", band.hz / 1000),
                            path: "equalizer.bands." + band.hz,
                            level: band.level,
                            range: ranges.find(range => range.hz === band.hz)
                        })));
                    }
                    ColumnLayout {
                        id: band
                        required property var modelData
                        readonly property int level: page.changes[modelData.path] ?? modelData.level
                        Layout.preferredWidth: Kirigami.Units.gridUnit * 4
                        QQC2.Label {
                            Layout.alignment: Qt.AlignHCenter
                            text: page.isOtherPreset ? "–" : page.signed(band.level)
                        }
                        QQC2.Slider {
                            Layout.alignment: Qt.AlignHCenter
                            Layout.preferredHeight: Kirigami.Units.gridUnit * 7
                            orientation: Qt.Vertical
                            from: band.modelData.range?.min ?? -10
                            to: band.modelData.range?.max ?? 10
                            stepSize: 1
                            snapMode: QQC2.Slider.SnapAlways
                            value: page.isOtherPreset ? 0 : band.level
                            onMoved: page.earcup.change(band.modelData.path, Math.round(value))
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
            Hint {
                visible: page.has("equalizer") && (page.isOtherPreset || !page.hasLevels)
                text: page.hasLevels
                    ? i18n("The headphones only tell the levels of the preset in use. Apply to see and change those of %1.", page.wanted("equalizer.preset"))
                    : i18n("The levels of this preset are fixed. Those of Manual and Custom can be changed.")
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
                // Switching the touch controls off sets it to none.
                enabled: page.wanted("touch_panel") !== false && page.options(path) !== undefined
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
