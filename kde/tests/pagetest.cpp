// Opens the page as System Settings does, with a fake `earcup` first in PATH. Needs no headphones.
// With PICTURES set to a folder it also saves what each page looks like.

#include <KCModule>
#include <KCModuleLoader>
#include <KPluginMetaData>

#include <QElapsedTimer>
#include <QJsonArray>
#include <QJsonDocument>
#include <QJsonObject>
#include <QQuickItem>
#include <QQuickWidget>
#include <QTemporaryDir>
#include <QTest>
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
        QFile file(QStringLiteral(STATUS));
        QVERIFY(file.open(QIODevice::ReadOnly));
        m_status = QJsonDocument::fromJson(file.readAll()).object();
        QVERIFY(!m_status.isEmpty());
        m_path = qgetenv("PATH");
    }

    void init()
    {
        // A TypeError in the QML is only a warning.
        QTest::failOnWarning(QRegularExpression(u"TypeError|ReferenceError|Unable to assign|Cannot"_s));
        qputenv("PATH", QByteArray(m_folder.path().toUtf8() + ":" + m_path));
        QFile::remove(m_folder.filePath(u"arguments"_s));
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

private:
    /// Makes an `earcup` that prints this.
    void answer(const QByteArray &output, int code = 0, int seconds = 0)
    {
        write(u"answer"_s, output);
        const QString folder = m_folder.path();
        const QString script = u"#!/bin/sh\necho \"$*\" > '%1/arguments'\n"
                               "[ %2 = 0 ] || exec sleep %2\ncat '%1/answer'\nexit %3\n"_s;
        write(u"earcup"_s, script.arg(folder).arg(seconds).arg(code).toUtf8());
        QFile::setPermissions(m_folder.filePath(u"earcup"_s), QFile::ReadOwner | QFile::WriteOwner | QFile::ExeOwner);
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

    QString arguments()
    {
        QFile file(m_folder.filePath(u"arguments"_s));
        return file.open(QIODevice::ReadOnly) ? QString::fromUtf8(file.readAll()).trimmed() : QString();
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
        QList<QQuickItem *> left{view->rootObject()};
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
    std::unique_ptr<QWidget> m_window;
    /// Belongs to the window, as in System Settings.
    KCModule *m_module = nullptr;
};

QTEST_MAIN(PageTest)

#include "pagetest.moc"
