// Opens the page as System Settings does, with a fake `earcup` first in PATH. Needs no headphones.
// With PICTURES set to a folder it also saves what each page looks like.

#include <KCModule>
#include <KCModuleLoader>
#include <KPluginMetaData>

#include <QElapsedTimer>
#include <QJsonArray>
#include <QJsonDocument>
#include <QJsonObject>
#include <QMap>
#include <QQmlListReference>
#include <QQuickItem>
#include <QQuickWidget>
#include <QQuickWindow>
#include <QTemporaryDir>
#include <QTest>
#include <QUrl>
#include <QWidget>

#include <algorithm>
#include <memory>

using namespace Qt::StringLiterals;

class PageTest : public QObject
{
    Q_OBJECT

private Q_SLOTS:
    void initTestCase()
    {
        QVERIFY(m_folder.isValid());
        QFile status(QStringLiteral(STATUS));
        QVERIFY(status.open(QIODevice::ReadOnly));
        m_status = QJsonDocument::fromJson(status.readAll()).object();
        QVERIFY(!m_status.isEmpty());
        QFile preview(QStringLiteral(PREVIEW));
        QVERIFY(preview.open(QIODevice::ReadOnly));
        m_preview = QJsonDocument::fromJson(preview.readAll()).object();
        QVERIFY(!m_preview.isEmpty());
        m_path = qgetenv("PATH");
    }

    void init()
    {
        // A TypeError in the QML is only a warning.
        QTest::failOnWarning(QRegularExpression(u"TypeError|ReferenceError|Unable to assign|Cannot"_s));
        qputenv("PATH", QByteArray(m_folder.path().toUtf8() + ":" + m_path));
        for (const auto name : {"arguments"_L1, "input"_L1, "finished"_L1}) {
            QFile::remove(m_folder.filePath(name));
        }
    }

    void cleanup()
    {
        m_window.reset();
        qputenv("PATH", m_path);
    }

    void showsTheSettings()
    {
        answer(m_status);
        open();
        QTRY_VERIFY(shows(u"WH-1000XM5"_s));
        QVERIFY(shows(u"Battery 73% · LDAC"_s));
        QVERIFY(shows(u"Firmware 2.3.1"_s));
        QVERIFY(shows(u"Clear Bass"_s));
        QVERIFY(shows(u"+10"_s));
        QVERIFY(shows(u"2.5 kHz"_s));
        QVERIFY(isChecked(u"Noise cancelling"_s));
        QVERIFY(!isChecked(u"Ambient sound"_s));
        QVERIFY(isChecked(u"Stay connected to two devices at once"_s));
        QVERIFY(!isChecked(u"Pause the music when you start talking"_s));
        QCOMPARE(chosen(), (QStringList{u"Noise cancelling and ambient sound"_s, u"Manual"_s,
                                        u"Automatic"_s, u"After a normal pause"_s,
                                        u"The phone’s own"_s, u"When taken off"_s}));
        QCOMPARE(arguments(), u"status --json"_s);
        picture(u"settings"_s);
    }

    /// Another headset: less to show, and values that can't be chosen.
    void showsOnlyWhatIsThere()
    {
        QJsonObject status = m_status;
        QJsonObject settings = status["settings"_L1].toObject();
        QJsonObject options = status["options"_L1].toObject();
        for (const auto name : {"equalizer"_L1, "speak_to_chat"_L1, "touch_panel"_L1, "battery"_L1}) {
            settings.remove(name);
            options.remove(name);
        }
        settings["auto_power_off"_L1] = u"after 1 hour"_s;
        settings["voice_assistant"_L1] = u"none"_s;
        options.remove("noise_control"_L1);
        status["settings"_L1] = settings;
        status["options"_L1] = options;
        answer(status);
        open();
        QTRY_VERIFY(shows(u"WH-1000XM5"_s));
        QVERIFY(shows(u"LDAC"_s));
        QVERIFY(!shows(u"Clear Bass"_s));
        QVERIFY(!shows(u"Equaliser"_s));
        QVERIFY(!shows(u"Touch controls on the ear cup"_s));
        QVERIFY(isChecked(u"Noise cancelling"_s));
        QCOMPARE(chosen(), (QStringList{u"Noise cancelling and ambient sound"_s, u"None"_s, u"after 1 hour"_s}));
        picture(u"less"_s);
    }

    void explainsErrors_data()
    {
        QTest::addColumn<QString>("kind");
        QTest::addColumn<QString>("title");
        QTest::newRow("not connected") << u"not_connected"_s << u"No headphones connected"_s;
        QTest::newRow("unsupported") << u"unsupported"_s << u"These headphones aren’t supported"_s;
        QTest::newRow("lost") << u"connection_lost"_s << u"The headphones don’t answer"_s;
        QTest::newRow("other") << u"other"_s << u"The settings can’t be read"_s;
    }

    void explainsErrors()
    {
        QFETCH(QString, kind);
        QFETCH(QString, title);
        answer({{u"error"_s, QJsonObject{{u"kind"_s, kind}, {u"message"_s, u"a reason"_s}}}}, 2);
        open();
        QTRY_VERIFY(shows(title));
        QVERIFY(!shows(u"Noise control"_s));
        QCOMPARE(shows(u"a reason"_s), kind != "not_connected"_L1);
        picture(kind);
    }

    void explainsAnAnswerThatMakesNoSense()
    {
        for (const QByteArray &output : {QByteArray(), QByteArray("panic"), QByteArray(R"({"settings": {}})")}) {
            answer(output, 101);
            open();
            QTRY_VERIFY(shows(u"The settings can’t be read"_s));
            m_window.reset();
        }
    }

    void explainsThatEarcupIsMissing()
    {
        qputenv("PATH", "/nonexistent");
        open();
        QTRY_VERIFY(shows(u"The earcup program isn’t installed"_s));
    }

    void letsYouChooseOneOfSeveral()
    {
        const QJsonArray devices{u"AA:BB:CC:DD:EE:01"_s, u"AA:BB:CC:DD:EE:02"_s};
        answer({{u"error"_s, QJsonObject{{u"kind"_s, u"several_connected"_s}, {u"message"_s, u"several"_s}, {u"devices"_s, devices}}}}, 2);
        open();
        QTRY_VERIFY(shows(u"Several headphones are connected"_s));
        picture(u"several"_s);
        answer(m_status);
        QQuickItem *button = find(u"AA:BB:CC:DD:EE:02"_s);
        QVERIFY(button);
        QVERIFY(QMetaObject::invokeMethod(button, "clicked"));
        QTRY_VERIFY(shows(u"WH-1000XM5"_s));
        QCOMPARE(arguments(), u"status --json --device AA:BB:CC:DD:EE:02"_s);
    }

    /// Reading may take a while; closing the page doesn't wait for it.
    void canBeClosedWhileReading()
    {
        answer(QByteArray(), 0, 30);
        open();
        QTRY_VERIFY(shows(u"Reading the settings…"_s));
        picture(u"reading"_s);
        QTest::ignoreMessage(QtWarningMsg, QRegularExpression(u"Destroyed while process"_s));
        QElapsedTimer timer;
        timer.start();
        m_window.reset();
        QVERIFY(timer.elapsed() < 5000);
    }

    void sendsOnlyWhatChanged()
    {
        openWith(m_status);
        QVERIFY(!m_module->needsSave());
        QVERIFY(m_module->buttons() == KCModule::Apply);
        press(u"Improve compressed music (DSEE)"_s);
        press(u"Ambient sound"_s);
        QTRY_VERIFY(m_module->needsSave());
        QTRY_VERIFY(isEnabled(u"Let voices through more"_s));
        press(slider(0), Qt::Key_Left, 8);
        press(list(1), Qt::Key_Down);
        press(list(2), Qt::Key_Down);
        QTRY_VERIFY(shows(u"12"_s));
        picture(u"changed"_s);
        QCOMPARE(commands(), QStringList{u"status --json"_s});

        const QJsonObject wanted{
            {u"dsee"_s, false},
            {u"noise_control"_s, QJsonObject{{u"mode"_s, u"ambient sound"_s}, {u"ambient_level"_s, 12}}},
            {u"equalizer"_s, QJsonObject{{u"preset"_s, u"Custom 1"_s}}},
            {u"speak_to_chat"_s, QJsonObject{{u"sensitivity"_s, u"high"_s}}},
        };
        QJsonObject after = with(u"dsee"_s, false);
        after = with(u"noise_control"_s,
                     QJsonObject{{u"mode"_s, u"ambient sound"_s}, {u"ambient_level"_s, 12}, {u"focus_on_voice"_s, false}},
                     after);
        answerApply(report({u"dsee"_s, u"noise_control"_s, u"equalizer"_s, u"speak_to_chat"_s}, {}, {}, after), 0, 1);
        m_module->save();
        QVERIFY(!m_module->needsSave());
        // All of it is there before the event loop runs again.
        QTRY_VERIFY(shows(u"Applying…"_s));
        QVERIFY(!isEnabled(u"Improve compressed music (DSEE)"_s));
        QVERIFY(!isChecked(u"Improve compressed music (DSEE)"_s));
        picture(u"applying"_s);
        QTRY_VERIFY(!shows(u"Applying…"_s));
        QCOMPARE(input(), wanted);
        QCOMPARE(commands(), (QStringList{u"status --json"_s, u"apply --json --device AA:BB:CC:DD:EE:FF"_s}));
        QVERIFY(!m_module->needsSave());
        QVERIFY(isChecked(u"Ambient sound"_s));
        QVERIFY(!isChecked(u"Improve compressed music (DSEE)"_s));
        // The page shows what was read, not what was asked for.
        QCOMPARE(chosen()[1], u"Manual"_s);
        QCOMPARE(chosen()[2], u"Automatic"_s);
    }

    void sendsTheLevelsOfBands()
    {
        openWith(m_status);
        press(slider(1), Qt::Key_Down);
        press(slider(2), Qt::Key_Down, 2);
        press(slider(3), Qt::Key_Up);
        QTRY_VERIFY(m_module->needsSave());
        answerApply(report({u"equalizer"_s}, {}, {}, m_status));
        m_module->save();
        QTRY_COMPARE(commands().size(), 2);
        QTRY_VERIFY(!shows(u"Applying…"_s));
        const QJsonArray bands{QJsonObject{{u"hz"_s, 1000}, {u"level"_s, 8}}, QJsonObject{{u"hz"_s, 400}, {u"level"_s, 8}}};
        QCOMPARE(input(), (QJsonObject{{u"equalizer"_s, QJsonObject{{u"clear_bass"_s, 9}, {u"bands"_s, bands}}}}));
    }

    /// Dragging changes the setting at every step, and the slider has to stay the same one.
    void aLevelCanBeDragged()
    {
        openWith(m_status);
        QQuickItem *const bass = slider(1);
        const auto view = m_module->widget()->findChild<QQuickWidget *>();
        reveal(bass);
        const auto handle = bass->property("handle").value<QQuickItem *>();
        const QPoint from = handle->mapToScene(QPointF(handle->width() / 2, handle->height() / 2)).toPoint();
        QTest::mousePress(view, Qt::LeftButton, {}, from);
        for (int step = 1; step <= 6; ++step) {
            QTest::mouseMove(view, from + QPoint(0, step * 10));
            QCoreApplication::processEvents();
        }
        QTest::mouseRelease(view, Qt::LeftButton, {}, from + QPoint(0, 60));
        QCOMPARE(slider(1), bass);
        QTRY_VERIFY(m_module->needsSave());
        QVERIFY(bass->property("value").toInt() < 8);
    }

    void resetGoesBackToWhatWasRead()
    {
        openWith(m_status);
        press(u"Improve compressed music (DSEE)"_s);
        press(u"Off"_s);
        press(list(1), Qt::Key_Down);
        QTRY_VERIFY(m_module->needsSave());
        QTRY_VERIFY(!isChecked(u"Noise cancelling"_s));
        m_module->load();
        QTRY_VERIFY(isChecked(u"Noise cancelling"_s));
        QVERIFY(!isChecked(u"Off"_s));
        QVERIFY(isChecked(u"Improve compressed music (DSEE)"_s));
        QCOMPARE(chosen()[1], u"Manual"_s);
        QVERIFY(shows(u"+10"_s));
        QTRY_VERIFY(!m_module->needsSave());

        press(slider(1), Qt::Key_Down);
        QTRY_COMPARE(slider(1)->property("value").toInt(), 9);
        QTRY_VERIFY(m_module->needsSave());
        m_module->load();
        QTRY_COMPARE(slider(1)->property("value").toInt(), 10);
        QTRY_VERIFY(!m_module->needsSave());
        QCOMPARE(commands(), QStringList{u"status --json"_s});
    }

    void changingItBackIsNoChange()
    {
        openWith(m_status);
        press(u"Improve compressed music (DSEE)"_s);
        press(slider(1), Qt::Key_Down);
        QTRY_VERIFY(m_module->needsSave());
        press(u"Improve compressed music (DSEE)"_s);
        press(slider(1), Qt::Key_Up);
        QTRY_VERIFY(!m_module->needsSave());
    }

    void someSettingsDependOnOthers()
    {
        openWith(m_status);
        // The level only in ambient sound mode.
        QVERIFY(!isEnabled(u"Let voices through more"_s));
        QVERIFY(!slider(0)->isEnabled());
        press(u"Ambient sound"_s);
        press(u"Let voices through more"_s);
        press(slider(0), Qt::Key_Left);
        QTRY_VERIFY(shows(u"19"_s));
        press(u"Off"_s);
        QTRY_VERIFY(shows(u"20"_s));
        QVERIFY(!isChecked(u"Let voices through more"_s));
        QVERIFY(!isEnabled(u"Let voices through more"_s));
        press(u"Noise cancelling"_s);
        QTRY_VERIFY(!m_module->needsSave());

        // The levels only of the preset in use.
        press(slider(1), Qt::Key_Down);
        QTRY_VERIFY(m_module->needsSave());
        press(list(1), Qt::Key_Down);
        QTRY_COMPARE(chosen()[1], u"Custom 1"_s);
        QTRY_VERIFY(!slider(1)->isEnabled());
        QVERIFY(shows(u"–"_s));
        QVERIFY(shows(u"The headphones only tell the levels of the preset in use. Apply to see and change those of Custom 1."_s));
        picture(u"preset"_s);
        press(list(1), Qt::Key_Up);
        QTRY_VERIFY(!m_module->needsSave());
        QVERIFY(slider(1)->isEnabled());
        press(list(1), Qt::Key_Up);
        QTRY_VERIFY(shows(u"The levels of this preset are fixed. Those of Manual and Custom can be changed."_s));
        press(list(1), Qt::Key_Down);

        // The voice assistant only with the touch panel.
        press(u"Touch controls on the ear cup"_s);
        QTRY_VERIFY(!list(4)->isEnabled());
    }

    void warnsBeforeApplying()
    {
        const QString multipoint = u"The headphones drop all their Bluetooth connections"_s;
        const QString priority = u"interrupts the sound and changes the codec"_s;
        const QString panel = u"also sets the voice assistant to none"_s;
        openWith(m_status);
        press(u"Improve compressed music (DSEE)"_s);
        QTRY_VERIFY(m_module->needsSave());
        QVERIFY(!mentions(multipoint) && !mentions(priority) && !mentions(panel));
        press(u"Stay connected to two devices at once"_s);
        QTRY_VERIFY(mentions(multipoint));
        press(u"Stable connection"_s);
        QTRY_VERIFY(mentions(priority));
        press(u"Touch controls on the ear cup"_s);
        QTRY_VERIFY(mentions(panel));
        QVERIFY(mentions(multipoint) && mentions(priority));
        picture(u"warnings"_s);
        QCOMPARE(commands(), QStringList{u"status --json"_s});
        m_module->load();
        QTRY_VERIFY(!mentions(multipoint) && !mentions(priority) && !mentions(panel));
    }

    void whatFailedStaysChanged()
    {
        openWith(m_status);
        press(u"Improve compressed music (DSEE)"_s);
        press(u"Spoken messages"_s);
        press(u"Stable connection"_s);
        press(u"Stay connected to two devices at once"_s);
        answerApply(report({u"voice_guidance"_s}, {{u"dsee"_s, u"not_kept"_s}, {u"connection_priority"_s, u"unsure"_s}},
                           {u"multipoint"_s}, with(u"voice_guidance"_s, false, with(u"connection_priority"_s, u"stable connection"_s))),
                    1);
        QTRY_VERIFY(m_module->needsSave());
        m_module->save();
        QTRY_VERIFY(mentions(u"DSEE: the headphones didn’t keep the change."_s));
        QVERIFY(mentions(u"Not tried, because the connection was lost: Two devices at once."_s));
        QVERIFY(mentions(u"The other changes were made."_s));
        QTRY_VERIFY(m_module->needsSave());
        QVERIFY(!isChecked(u"Improve compressed music (DSEE)"_s));
        QVERIFY(!isChecked(u"Stay connected to two devices at once"_s));
        QVERIFY(!isChecked(u"Spoken messages"_s));
        picture(u"failed"_s);

        // Only those are sent again. The one that wasn't sure is that way now.
        answerApply(report({u"dsee"_s, u"multipoint"_s}, {}, {}, m_status));
        m_module->save();
        QTRY_COMPARE(commands().size(), 3);
        QTRY_VERIFY(!shows(u"Applying…"_s));
        QCOMPARE(input(), (QJsonObject{{u"dsee"_s, false}, {u"multipoint"_s, false}}));
        QTRY_VERIFY(!mentions(u"didn’t keep"_s));
        QVERIFY(!m_module->needsSave());
    }

    /// `earcup apply` can fail as a whole, and then nothing was changed.
    void readsAgainAfterAnError()
    {
        openWith(m_status);
        press(u"Improve compressed music (DSEE)"_s);
        QTRY_VERIFY(m_module->needsSave());
        answerApply(QJsonDocument(QJsonObject{{u"error"_s, QJsonObject{{u"kind"_s, u"invalid"_s}, {u"message"_s, u"nothing changed: a <reason>"_s}}}}).toJson(), 2);
        m_module->save();
        QTRY_VERIFY(mentions(u"Nothing was changed. a &lt;reason>"_s));
        QTRY_COMPARE(commands().size(), 3);
        QCOMPARE(commands()[2], u"status --json"_s);
        QTRY_VERIFY(m_module->needsSave());
        QVERIFY(!isChecked(u"Improve compressed music (DSEE)"_s));
    }

    /// The headphones may be gone for a while. What was picked is still there when they come back.
    void keepsTheChangesUntilTheHeadphonesAreBack()
    {
        openWith(m_status);
        press(u"Improve compressed music (DSEE)"_s);
        press(u"Spoken messages"_s);
        QTRY_VERIFY(m_module->needsSave());
        QJsonObject lost = QJsonDocument::fromJson(report({u"voice_guidance"_s}, {}, {u"dsee"_s}, {})).object();
        lost["status"_L1] = QJsonValue::Null;
        answerApply(QJsonDocument(lost).toJson(), 1);
        answer({{u"error"_s, QJsonObject{{u"kind"_s, u"not_connected"_s}, {u"message"_s, u"gone"_s}}}}, 2);
        m_module->save();
        QTRY_VERIFY(shows(u"No headphones connected"_s));
        QVERIFY(mentions(u"Not tried, because the connection was lost: DSEE."_s));
        QTRY_VERIFY(!m_module->needsSave());

        answer(with(u"voice_guidance"_s, false));
        refresh();
        QTRY_VERIFY(shows(u"WH-1000XM5"_s));
        QTRY_VERIFY(m_module->needsSave());
        QVERIFY(!isChecked(u"Improve compressed music (DSEE)"_s));
        QVERIFY(!mentions(u"Not tried"_s));

        // Others have nothing to do with it.
        QJsonObject other = m_status;
        other["device"_L1] = u"AA:BB:CC:DD:EE:01"_s;
        answer(other);
        refresh();
        QTRY_VERIFY(isChecked(u"Improve compressed music (DSEE)"_s));
        QTRY_VERIFY(!m_module->needsSave());
    }

    void readsAgainAfterAnAnswerThatMakesNoSense()
    {
        openWith(m_status);
        press(u"Improve compressed music (DSEE)"_s);
        press(u"Spoken messages"_s);
        QTRY_VERIFY(m_module->needsSave());
        answerApply("panic", 101);
        answer(with(u"dsee"_s, false));
        m_module->save();
        QTRY_VERIFY(mentions(u"Some changes may have been made."_s));
        QTRY_VERIFY(m_module->needsSave());
        answerApply(report({u"voice_guidance"_s}, {}, {}, m_status));
        m_module->save();
        QTRY_COMPARE(commands().size(), 4);
        QTRY_COMPARE(input(), (QJsonObject{{u"voice_guidance"_s, false}}));
    }

    /// Making a new list chooses its first entry, which isn't always the right one.
    void listsShowTheNewValue()
    {
        const QJsonObject none = with(u"voice_assistant"_s, u"none"_s);
        openWith(with(u"auto_power_off"_s, u"after 1 hour"_s, none));
        QCOMPARE(chosen().mid(4), (QStringList{u"None"_s, u"after 1 hour"_s}));
        press(list(4), Qt::Key_Down);
        press(list(5), Qt::Key_Down, 2);
        QTRY_COMPARE(chosen().mid(4), (QStringList{u"The phone’s own"_s, u"Never"_s}));
        answerApply(report({u"voice_assistant"_s, u"auto_power_off"_s}, {}, {}, with(u"auto_power_off"_s, u"never"_s)));
        QTRY_VERIFY(m_module->needsSave());
        m_module->save();
        QTRY_COMPARE(commands().size(), 2);
        QTRY_VERIFY(!shows(u"Applying…"_s));
        QCOMPARE(chosen().mid(4), (QStringList{u"The phone’s own"_s, u"Never"_s}));
        QVERIFY(!m_module->needsSave());
        press(list(5), Qt::Key_Up);
        QTRY_COMPARE(chosen()[5], u"When taken off"_s);
    }

    /// OK applies and closes in the same moment, and `earcup` still has to finish.
    void finishesWhenThePageIsClosed_data()
    {
        QTest::addColumn<bool>("isLater");
        QTest::newRow("at once, as OK does") << false;
        QTest::newRow("halfway") << true;
    }

    void finishesWhenThePageIsClosed()
    {
        QFETCH(bool, isLater);
        openWith(m_status);
        press(u"Improve compressed music (DSEE)"_s);
        QTRY_VERIFY(m_module->needsSave());
        answerApply(report({u"dsee"_s}, {}, {}, m_status), 0, 1);
        QElapsedTimer timer;
        timer.start();
        m_module->save();
        if (isLater) {
            QTRY_VERIFY(shows(u"Applying…"_s));
        }
        m_window.reset();
        QVERIFY(timer.elapsed() < 900);
        QVERIFY(!QFile::exists(m_folder.filePath(u"finished"_s)));
        QTRY_VERIFY(QFile::exists(m_folder.filePath(u"finished"_s)));
        QCOMPARE(input(), (QJsonObject{{u"dsee"_s, false}}));
    }

    void explainsThatEarcupWasRemoved()
    {
        openWith(m_status);
        press(u"Improve compressed music (DSEE)"_s);
        QTRY_VERIFY(m_module->needsSave());
        qputenv("PATH", "/nonexistent");
        m_module->save();
        QTRY_VERIFY(shows(u"The earcup program isn’t installed"_s));
        QTRY_VERIFY(!m_module->needsSave());
    }

    void backsUp()
    {
        openWith(m_status);
        press(u"Improve compressed music (DSEE)"_s);
        QTRY_VERIFY(m_module->needsSave());
        prepare(u"backup"_s, QJsonDocument(QJsonObject{{u"file"_s, u"/backups/<new>.json"_s}, {u"settings"_s, QJsonObject()}}).toJson(), 0, 1);
        trigger(u"Back Up"_s);
        QTRY_VERIFY(shows(u"Backing up…"_s));
        QVERIFY(!m_module->needsSave());
        QTRY_VERIFY(mentions(u"Saved a backup: /backups/&lt;new>.json"_s));
        QCOMPARE(commands(), (QStringList{u"status --json"_s, u"backup --json --device AA:BB:CC:DD:EE:FF"_s}));
        // It has nothing to do with what isn't applied yet.
        QTRY_VERIFY(m_module->needsSave());
        QVERIFY(!isChecked(u"Improve compressed music (DSEE)"_s));
        picture(u"backed-up"_s);
    }

    void saysWhyThereIsNoBackup()
    {
        openWith(m_status);
        prepare(u"backup"_s, error(u"other"_s, u"no backup made: the headset didn't answer about dsee. Try again"_s), 2, 0);
        trigger(u"Back Up"_s);
        QTRY_VERIFY(mentions(u"No backup was made. the headset didn't answer about dsee. Try again"_s));
        QTRY_COMPARE(arguments(), u"status --json"_s);
    }

    /// Half a backup would be in the way of every later change.
    void finishesTheBackupWhenThePageIsClosed()
    {
        openWith(m_status);
        prepare(u"backup"_s, "{}", 0, 1);
        trigger(u"Back Up"_s);
        m_window.reset();
        QTRY_VERIFY(QFile::exists(m_folder.filePath(u"finished"_s)));
    }

    void restoresABackup()
    {
        openWith(m_status);
        press(u"Improve compressed music (DSEE)"_s);
        QTRY_VERIFY(m_module->needsSave());
        prepare(u"compare"_s, QJsonDocument(m_preview).toJson(), 1, 1);
        trigger(u"Restore…"_s);
        QTRY_VERIFY(shows(u"Comparing…"_s));
        QTRY_VERIFY(shows(u"Restore this backup?"_s));
        QVERIFY(mentions(u"WH-1000XM5, "_s) && mentions(u"2026"_s));
        QVERIFY(shows(u"Equaliser"_s));
        QVERIFY(shows(u"never → when taken off"_s));
        QVERIFY(mentions(u"The headphones drop all their Bluetooth connections for a few seconds."_s));
        QVERIFY(mentions(u"This interrupts the sound and changes the codec."_s));
        QVERIFY(mentions(u"didn’t apply is dropped"_s));
        QVERIFY(!mentions(u"The backup is from firmware"_s));
        QVERIFY(!shows(u"These differ, but can’t be restored:"_s));
        picture(u"restore"_s);
        const QString dryRun = u"restore --dry-run --json --device AA:BB:CC:DD:EE:FF"_s;
        QCOMPARE(commands(), (QStringList{u"status --json"_s, dryRun}));

        prepare(u"restore"_s, restored({}, {}, {}), 0, 1);
        click(u"Restore"_s);
        QTRY_VERIFY(shows(u"Restoring…"_s));
        QTRY_VERIFY(mentions(u"All settings are as in the backup."_s));
        QTRY_COMPARE(commands().size(), 4);
        QCOMPARE(commands().mid(2), (QStringList{u"restore --yes --json --device AA:BB:CC:DD:EE:FF /backups/one.json"_s, u"status --json"_s}));
        QTRY_VERIFY(!shows(u"Reading…"_s));
        QVERIFY(!m_module->needsSave());
        QVERIFY(isChecked(u"Improve compressed music (DSEE)"_s));
        QVERIFY(!shows(u"Restore this backup?"_s));
        picture(u"restored"_s);
    }

    void restoringCanBeCancelled()
    {
        openWith(m_status);
        press(u"Improve compressed music (DSEE)"_s);
        prepare(u"compare"_s, QJsonDocument(m_preview).toJson(), 1, 0);
        trigger(u"Restore…"_s);
        QTRY_VERIFY(shows(u"Restore this backup?"_s));
        click(u"Cancel"_s);
        QTRY_VERIFY(!shows(u"Restore this backup?"_s));
        QCOMPARE(commands().size(), 2);
        QVERIFY(m_module->needsSave());
        // The same answer again opens it again.
        trigger(u"Restore…"_s);
        QTRY_VERIFY(shows(u"Restore this backup?"_s));
    }

    void saysWhatCantBeRestored()
    {
        openWith(m_status);
        QJsonObject preview = m_preview;
        preview["skipped"_L1] = QJsonArray{QJsonObject{{u"setting"_s, u"Quick access"_s}, {u"reason"_s, u"earcup can't set it"_s}}};
        preview["changes"_L1] = QJsonArray{m_preview["changes"_L1][1]};
        preview["drops_connections"_L1] = false;
        preview["changes_codec"_L1] = false;
        preview["firmware"_L1] = u"1.0.0"_s;
        prepare(u"compare"_s, QJsonDocument(preview).toJson(), 1, 0);
        trigger(u"Restore…"_s);
        QTRY_VERIFY(shows(u"These differ, but can’t be restored:"_s));
        QVERIFY(shows(u"earcup can't set it"_s));
        QVERIFY(mentions(u"The backup is from firmware 1.0.0, and the headphones have 2.3.1 now."_s));
        QVERIFY(!mentions(u"Bluetooth connections"_s));
        picture(u"skipped"_s);
        prepare(u"restore"_s, restored({}, {}, {u"Quick access"_s}), 1, 0);
        click(u"Restore"_s);
        QTRY_VERIFY(mentions(u"Still different: Quick access."_s));
        // It takes a moment to fade.
        QTRY_VERIFY(!shows(u"Cancel"_s));

        preview["changes"_L1] = QJsonArray();
        prepare(u"compare"_s, QJsonDocument(preview).toJson(), 1, 0);
        QTRY_VERIFY(!shows(u"Reading…"_s));
        trigger(u"Restore…"_s);
        QTRY_VERIFY(shows(u"There is nothing to restore"_s));
        QVERIFY(!shows(u"Restore"_s));
        QVERIFY(shows(u"Close"_s));
    }

    void saysWhenABackupIsTheSame()
    {
        openWith(m_status);
        QJsonObject preview = m_preview;
        preview["changes"_L1] = QJsonArray();
        preview["drops_connections"_L1] = false;
        preview["changes_codec"_L1] = false;
        prepare(u"compare"_s, QJsonDocument(preview).toJson(), 0, 0);
        trigger(u"Restore…"_s);
        QTRY_VERIFY(shows(u"The headphones already have these settings."_s));
        QVERIFY(!shows(u"Restore"_s));
        picture(u"same"_s);
    }

    /// Without a backup, or with a file that isn't one, another file can be picked.
    void anotherFileCanBePicked()
    {
        openWith(m_status);
        prepare(u"compare"_s, error(u"no_backup"_s, u"no backup"_s), 2, 0);
        trigger(u"Restore…"_s);
        QTRY_VERIFY(shows(u"There is no backup of these headphones yet"_s));
        QVERIFY(shows(u"Other File…"_s));
        QVERIFY(!shows(u"Restore"_s));
        picture(u"no-backup"_s);
        click(u"Close"_s);
        QTRY_VERIFY(!shows(u"Other File…"_s));

        prepare(u"compare"_s, error(u"other"_s, u"/a file.json isn't an earcup backup"_s), 2, 0);
        pick(QUrl::fromLocalFile(u"/a file.json"_s));
        QTRY_VERIFY(shows(u"/a file.json isn't an earcup backup"_s));
        QCOMPARE(arguments(), u"restore --dry-run --json --device AA:BB:CC:DD:EE:FF /a file.json"_s);
        click(u"Close"_s);
        QTRY_VERIFY(!shows(u"Other File…"_s));

        // Never the newest one instead.
        const qsizetype before = commands().size();
        pick(QUrl(u"https://example.com/one.json"_s));
        QTRY_VERIFY(shows(u"The file has to be on this computer."_s));
        QCOMPARE(commands().size(), before);
    }

    void saysWhatWasntRestored()
    {
        openWith(m_status);
        prepare(u"compare"_s, QJsonDocument(m_preview).toJson(), 1, 0);
        trigger(u"Restore…"_s);
        QTRY_VERIFY(shows(u"Restore this backup?"_s));
        prepare(u"restore"_s, restored({{u"DSEE"_s, u"not_kept"_s}}, {u"Multipoint"_s}, {u"DSEE"_s, u"Multipoint"_s}), 1, 0);
        click(u"Restore"_s);
        QTRY_VERIFY(mentions(u"DSEE: the headphones didn’t keep the change."_s));
        QVERIFY(mentions(u"Not tried, because the connection was lost: Multipoint."_s));
        QVERIFY(mentions(u"The other changes were made."_s));
        QTRY_COMPARE(arguments(), u"status --json"_s);
    }

    void saysWhyRestoringFailed_data()
    {
        QTest::addColumn<QByteArray>("answer");
        QTest::addColumn<QString>("text");
        QTest::newRow("before") << error(u"connection_lost"_s, u"nothing changed: gone"_s) << u"Nothing was changed. The headphones don’t answer."_s;
        QTest::newRow("after") << error(u"connection_lost"_s, u"some settings may have changed"_s) << u"Restoring wasn’t finished: some settings may have changed"_s;
        QTest::newRow("panic") << QByteArray("panic") << u"Some changes may have been made."_s;
    }

    void saysWhyRestoringFailed()
    {
        QFETCH(QByteArray, answer);
        QFETCH(QString, text);
        openWith(m_status);
        prepare(u"compare"_s, QJsonDocument(m_preview).toJson(), 1, 0);
        trigger(u"Restore…"_s);
        QTRY_VERIFY(shows(u"Restore this backup?"_s));
        prepare(u"restore"_s, answer, 2, 0);
        click(u"Restore"_s);
        QTRY_VERIFY(mentions(text));
        QTRY_COMPARE(arguments(), u"status --json"_s);
    }

    /// When they are gone there is nothing to pick a file for.
    void comparingNeedsTheHeadphones()
    {
        openWith(m_status);
        const QByteArray gone = error(u"not_connected"_s, u"gone"_s);
        prepare(u"compare"_s, gone, 2, 0);
        answer(gone, 2);
        trigger(u"Restore…"_s);
        QTRY_VERIFY(mentions(u"The backup can’t be compared. No headphones connected."_s));
        QTRY_VERIFY(shows(u"No headphones connected"_s));
        QVERIFY(!shows(u"Other File…"_s));
    }

    void finishesRestoringWhenThePageIsClosed()
    {
        openWith(m_status);
        prepare(u"compare"_s, QJsonDocument(m_preview).toJson(), 1, 0);
        trigger(u"Restore…"_s);
        QTRY_VERIFY(shows(u"Restore this backup?"_s));
        prepare(u"restore"_s, restored({}, {}, {}), 0, 1);
        click(u"Restore"_s);
        QTRY_VERIFY(shows(u"Restoring…"_s));
        m_window.reset();
        QVERIFY(!QFile::exists(m_folder.filePath(u"finished"_s)));
        QTRY_VERIFY(QFile::exists(m_folder.filePath(u"finished"_s)));
    }

private:
    /// Makes an `earcup` that prints this, for `status`.
    void answer(const QByteArray &output, int code = 0, int seconds = 0)
    {
        prepare(u"status"_s, output, code, seconds);
    }

    /// The same for `apply`, which also keeps its input, and leaves a file when it's done, as
    /// `backup` and `restore` do.
    void answerApply(const QByteArray &output, int code = 0, int seconds = 0)
    {
        prepare(u"apply"_s, output, code, seconds);
    }

    /// `compare` is `restore --dry-run`.
    void prepare(const QString &command, const QByteArray &output, int code, int seconds)
    {
        write(u"answer-"_s + command, output);
        const QString folder = m_folder.path();
        write(u"run-"_s + command, u"%1 %2"_s.arg(seconds).arg(code).toUtf8());
        const QString script = u"#!/bin/sh\n"
                               "echo \"$*\" >> '%1/arguments'\n"
                               "name=$1\n"
                               "[ \"$2\" != --dry-run ] || name=compare\n"
                               "read -r seconds code < '%1/run-'\"$name\"\n"
                               "if [ \"$name\" = status ]; then\n"
                               "  [ \"$seconds\" = 0 ] || exec sleep \"$seconds\"\n"
                               "else\n"
                               "  cat > '%1/input'\n"
                               "  sleep \"$seconds\"\n"
                               "  [ \"$name\" = compare ] || touch '%1/finished'\n"
                               "fi\n"
                               "cat '%1/answer-'\"$name\"\n"
                               "exit \"$code\"\n"_s;
        write(u"earcup"_s, script.arg(folder).toUtf8());
        QFile::setPermissions(m_folder.filePath(u"earcup"_s), QFile::ReadOwner | QFile::WriteOwner | QFile::ExeOwner);
    }

    /// What `earcup apply --json` prints. `failed` has the kinds of the errors.
    static QByteArray report(const QStringList &applied, const QMap<QString, QString> &failed, const QStringList &left, const QJsonObject &status)
    {
        QJsonArray applies, fails, leaves;
        for (const QString &setting : applied) {
            applies << QJsonObject{{u"setting"_s, setting}};
        }
        for (auto it = failed.begin(); it != failed.end(); ++it) {
            fails << QJsonObject{{u"setting"_s, it.key()}, {u"error"_s, QJsonObject{{u"kind"_s, it.value()}, {u"message"_s, u"a reason"_s}}}};
        }
        for (const QString &setting : left) {
            leaves << QJsonObject{{u"setting"_s, setting}};
        }
        return QJsonDocument(QJsonObject{{u"backup"_s, QJsonValue::Null},
                                         {u"applied"_s, applies},
                                         {u"failed"_s, fails},
                                         {u"not_tried"_s, leaves},
                                         {u"status"_s, status}})
            .toJson();
    }

    static QByteArray error(const QString &kind, const QString &message)
    {
        return QJsonDocument(QJsonObject{{u"error"_s, QJsonObject{{u"kind"_s, kind}, {u"message"_s, message}}}}).toJson();
    }

    /// What `earcup restore --yes --json` prints. `failed` has the kinds of the errors.
    static QByteArray restored(const QMap<QString, QString> &failed, const QStringList &left, const QStringList &different)
    {
        QJsonObject answer = QJsonDocument::fromJson(report({u"Noise button"_s}, failed, left, {})).object();
        answer["restored"_L1] = answer.take("applied"_L1);
        answer.remove("status"_L1);
        QJsonArray differences;
        for (const QString &setting : different) {
            differences << QJsonObject{{u"setting"_s, setting}};
        }
        answer["differences"_L1] = differences;
        return QJsonDocument(answer).toJson();
    }

    /// The usual status with one setting changed.
    QJsonObject with(const QString &setting, const QJsonValue &value, QJsonObject status = {}) const
    {
        if (status.isEmpty()) {
            status = m_status;
        }
        QJsonObject settings = status["settings"_L1].toObject();
        settings[setting] = value;
        status["settings"_L1] = settings;
        return status;
    }

    void answer(const QJsonObject &output, int code = 0)
    {
        answer(QJsonDocument(output).toJson(), code);
    }

    void write(const QString &name, const QByteArray &content)
    {
        QFile file(m_folder.filePath(name));
        QVERIFY(file.open(QIODevice::WriteOnly));
        file.write(content);
    }

    QByteArray content(const QString &name) const
    {
        QFile file(m_folder.filePath(name));
        return file.open(QIODevice::ReadOnly) ? file.readAll() : QByteArray();
    }

    /// The arguments of every `earcup` that was started.
    QStringList commands() const
    {
        return QString::fromUtf8(content(u"arguments"_s)).split(u'\n', Qt::SkipEmptyParts);
    }

    QString arguments() const
    {
        return commands().value(commands().size() - 1);
    }

    /// What the last `earcup apply` was given.
    QJsonObject input() const
    {
        return QJsonDocument::fromJson(content(u"input"_s)).object();
    }

    void openWith(const QJsonObject &status)
    {
        answer(status);
        open();
        QTRY_VERIFY(shows(u"WH-1000XM5"_s));
        QTRY_VERIFY(!shows(u"Reading…"_s));
    }

    void open()
    {
        const KPluginMetaData page(QStringLiteral(PAGE));
        QVERIFY(page.isValid());
        m_window = std::make_unique<QWidget>();
        m_window->resize(800, 1300);
        m_module = KCModuleLoader::loadModule(page, m_window.get());
        QVERIFY(m_module);
        QCOMPARE_NE(m_module->metaObject()->className(), "KCMError");
        m_module->widget()->setParent(m_window.get());
        m_module->widget()->resize(m_window->size());
        m_module->load();
        m_window->show();
    }

    QList<QQuickItem *> items() const
    {
        QList<QQuickItem *> found;
        const auto view = m_module->widget()->findChild<QQuickWidget *>();
        // Dialogs are next to the page, not in it.
        QList<QQuickItem *> left{view->quickWindow()->contentItem()};
        while (!left.isEmpty()) {
            QQuickItem *item = left.takeFirst();
            if (item->isVisible()) {
                found << item;
                left = item->childItems() + left;
            }
        }
        return found;
    }

    QQuickItem *find(const QString &text) const
    {
        const auto all = items();
        const auto it = std::ranges::find_if(all, [&text](QQuickItem *item) {
            return item->property("text").toString() == text;
        });
        return it == all.end() ? nullptr : *it;
    }

    bool shows(const QString &text) const
    {
        return find(text) != nullptr;
    }

    bool isChecked(const QString &text) const
    {
        const auto all = items();
        return std::ranges::any_of(all, [&text](QQuickItem *item) {
            return item->property("text").toString() == text && item->property("checked").toBool();
        });
    }

    /// What the lists show, from top to bottom.
    QStringList chosen() const
    {
        QStringList texts;
        const auto all = items();
        for (QQuickItem *item : all) {
            if (item->inherits("QQuickComboBox")) {
                texts << item->property("displayText").toString();
            }
        }
        return texts;
    }

    bool isEnabled(const QString &text) const
    {
        const QQuickItem *item = find(text);
        return item && item->isEnabled();
    }

    /// Whether a text that may have more in it is on the page.
    bool mentions(const QString &part) const
    {
        const auto all = items();
        return std::ranges::any_of(all, [&part](QQuickItem *item) {
            return item->property("text").toString().contains(part);
        });
    }

    QQuickItem *nth(const char *type, int index) const
    {
        const auto all = items();
        for (QQuickItem *item : all) {
            if (item->inherits(type) && index-- == 0) {
                return item;
            }
        }
        return nullptr;
    }

    /// 0 is the ambient sound level, 1 Clear Bass, and then the bands.
    QQuickItem *slider(int index) const
    {
        return nth("QQuickSlider", index);
    }

    /// Those of `chosen`.
    QQuickItem *list(int index) const
    {
        return nth("QQuickComboBox", index);
    }

    /// Scrolls to it.
    void reveal(QQuickItem *item) const
    {
        for (QQuickItem *parent = item->parentItem(); parent; parent = parent->parentItem()) {
            if (parent->inherits("QQuickFlickable")) {
                const qreal y = item->mapToItem(parent->property("contentItem").value<QQuickItem *>(), QPointF()).y();
                const qreal most = parent->property("contentHeight").toReal() - parent->height();
                parent->setProperty("contentY", std::clamp(y - 100, 0.0, std::max(most, 0.0)));
            }
        }
    }

    /// Clicks on a box or button with this text, as with a mouse.
    void press(const QString &text) const
    {
        QQuickItem *const item = find(text);
        QVERIFY2(item && item->isEnabled(), qPrintable(text));
        reveal(item);
        const QPoint middle = item->mapToScene(QPointF(item->height() / 2, item->height() / 2)).toPoint();
        QTest::mouseClick(m_module->widget()->findChild<QQuickWidget *>(), Qt::LeftButton, {}, middle);
    }

    void press(QQuickItem *item, Qt::Key key, int times = 1) const
    {
        QVERIFY(item && item->isEnabled());
        item->forceActiveFocus();
        for (int i = 0; i < times; ++i) {
            QTest::keyClick(m_module->widget()->findChild<QQuickWidget *>(), key);
        }
    }

    /// Presses a button of the dialog, which takes no clicks until it's fully open.
    void click(const QString &text) const
    {
        QTRY_VERIFY2(isEnabled(text), qPrintable(text));
        QVERIFY(QMetaObject::invokeMethod(find(text), "click"));
    }

    void refresh() const
    {
        trigger(u"Refresh"_s);
    }

    /// Presses a button in the title bar of the window.
    void trigger(const QString &text) const
    {
        const auto page = m_module->widget()->findChild<QQuickWidget *>()->rootObject()->property("pageStack").value<QObject *>();
        const QQmlListReference actions(page->property("currentItem").value<QObject *>(), "actions");
        for (qsizetype i = 0; i < actions.count(); ++i) {
            if (actions.at(i)->property("text").toString() == text) {
                QTRY_VERIFY(actions.at(i)->property("enabled").toBool());
                QVERIFY(QMetaObject::invokeMethod(actions.at(i), "trigger"));
                return;
            }
        }
        QFAIL(qPrintable(text));
    }

    /// As if the file dialog had it.
    void pick(const QUrl &file) const
    {
        const auto page = m_module->widget()->findChild<QQuickWidget *>()->rootObject()->property("pageStack").value<QObject *>();
        const auto earcup = page->property("currentItem").value<QObject *>()->property("earcup").value<QObject *>();
        QVERIFY(QMetaObject::invokeMethod(earcup, "compare", Q_ARG(QUrl, file)));
    }

    void picture(const QString &name)
    {
        const QString folder = qEnvironmentVariable("PICTURES");
        if (!folder.isEmpty()) {
            QTest::qWait(400);
            QVERIFY(m_window->grab().save(folder + u'/' + name + u".png"));
        }
    }

    QTemporaryDir m_folder;
    QByteArray m_path;
    QJsonObject m_status;
    /// A backup in which everything is different.
    QJsonObject m_preview;
    std::unique_ptr<QWidget> m_window;
    /// Belongs to the window, as in System Settings.
    KCModule *m_module = nullptr;
};

QTEST_MAIN(PageTest)

#include "pagetest.moc"
