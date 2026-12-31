#include "earcup.h"

#include <QJsonArray>
#include <QJsonDocument>
#include <QSet>
#include <QStandardPaths>

#include <algorithm>

using namespace Qt::StringLiterals;

namespace
{
/// A process that goes on after its page is gone. The destructor of `QProcess` kills it unless it
/// isn't running, and a change shouldn't be stopped halfway.
class Unstoppable : public QProcess
{
public:
    using QProcess::QProcess;

    ~Unstoppable() override
    {
        setProcessState(NotRunning);
    }
};

/// An answer from before `options` can't be used either.
bool isUsable(const QJsonObject &status)
{
    return status["settings"_L1].isObject() && status["options"_L1].isObject();
}

/// The answer to anything but reading. One that has neither an error nor `key` makes no sense.
QJsonObject parse(const QByteArray &output, QLatin1StringView key)
{
    const QJsonObject answer = QJsonDocument::fromJson(output).object();
    if (answer["error"_L1].isObject() || answer.contains(key)) {
        return answer;
    }
    return {{u"error"_s, QJsonObject{{u"kind"_s, u"unreadable"_s}}}};
}

/// A setting by its path. Undefined if the headset hasn't got it.
QJsonValue at(const QJsonObject &settings, const QString &path)
{
    QJsonValue value = settings;
    const QStringList keys = path.split(u'.');
    for (const QString &key : keys) {
        if (value.isArray()) {
            const QJsonArray bands = value.toArray();
            const auto band = std::ranges::find_if(bands, [&key](const QJsonValue &band) {
                return band["hz"_L1].toInt() == key.toInt();
            });
            value = band == bands.end() ? QJsonValue(QJsonValue::Undefined) : (*band)["level"_L1];
        } else {
            value = value[key];
        }
    }
    return value;
}
}

Earcup::Earcup(QObject *parent)
    : QObject(parent)
{
}

QJsonObject Earcup::status() const
{
    return m_status;
}

QString Earcup::errorKind() const
{
    return m_errorKind;
}

QString Earcup::errorMessage() const
{
    return m_errorMessage;
}

QStringList Earcup::devices() const
{
    return m_devices;
}

bool Earcup::isBusy() const
{
    return !m_process.isNull();
}

QString Earcup::task() const
{
    return m_task;
}

QJsonObject Earcup::changes() const
{
    return m_changes;
}

QJsonObject Earcup::outcome() const
{
    return m_outcome;
}

QJsonObject Earcup::comparison() const
{
    return m_comparison;
}

bool Earcup::isRead() const
{
    return !m_status.isEmpty();
}

bool Earcup::canApply() const
{
    return isRead() && !isBusy() && !m_changes.isEmpty();
}

void Earcup::read()
{
    if (isBusy()) {
        return;
    }
    setOutcome({});
    startReading();
}

void Earcup::choose(const QString &device)
{
    m_device = device;
    read();
}

void Earcup::change(const QString &path, const QJsonValue &wanted)
{
    if (!isRead() || isBusy()) {
        return;
    }
    m_changesFor = m_status.value("device"_L1).toString();
    m_changes[path] = wanted;
    dropImpossibleChanges();
    Q_EMIT changesChanged();
}

void Earcup::reset()
{
    if (isBusy()) {
        return;
    }
    m_changes = {};
    setOutcome({});
    Q_EMIT changesChanged();
}

void Earcup::apply()
{
    if (!canApply()) {
        return;
    }
    setOutcome({});
    const QStringList arguments{u"apply"_s, u"--json"_s, u"--device"_s, m_changesFor};
    const QByteArray input = QJsonDocument(request()).toJson(QJsonDocument::Compact);
    start(u"apply"_s, new Unstoppable(this), arguments, input, [this](const QByteArray &output) {
        finishApplying(output);
    });
}

void Earcup::backUp()
{
    if (!isRead() || isBusy()) {
        return;
    }
    setOutcome({});
    const QStringList arguments{u"backup"_s, u"--json"_s, u"--device"_s, m_status.value("device"_L1).toString()};
    start(u"backup"_s, new Unstoppable(this), arguments, {}, [this](const QByteArray &output) {
        finishBackingUp(output);
    });
}

void Earcup::compare(const QUrl &file)
{
    if (!isRead() || isBusy()) {
        return;
    }
    setOutcome({});
    setComparison({});
    QStringList arguments{u"restore"_s, u"--dry-run"_s, u"--json"_s, u"--device"_s, m_status.value("device"_L1).toString()};
    if (!file.isEmpty()) {
        // Without a path it would be the newest, which isn't the one that was picked.
        if (!file.isLocalFile()) {
            setComparison({{u"error"_s, QJsonObject{{u"kind"_s, u"not_local"_s}}}});
            return;
        }
        arguments << file.toLocalFile();
    }
    start(u"compare"_s, new QProcess(this), arguments, {}, [this](const QByteArray &output) {
        finishComparing(output);
    });
}

void Earcup::restore()
{
    // The file by name: the newest may be another one by now.
    const QString file = m_comparison.value("file"_L1).toString();
    if (!isRead() || isBusy() || file.isEmpty()) {
        return;
    }
    setOutcome({});
    m_changes = {};
    const QStringList arguments{u"restore"_s, u"--yes"_s, u"--json"_s, u"--device"_s, m_status.value("device"_L1).toString(), file};
    start(u"restore"_s, new Unstoppable(this), arguments, {}, [this](const QByteArray &output) {
        finishRestoring(output);
    });
    Q_EMIT changesChanged();
}

void Earcup::startReading()
{
    QStringList arguments{u"status"_s, u"--json"_s};
    if (!m_device.isEmpty()) {
        arguments << u"--device"_s << m_device;
    }
    // Reading may be stopped halfway, which is what QProcess does when the page is closed.
    start(u"status"_s, new QProcess(this), arguments, {}, [this](const QByteArray &output) {
        finishReading(output);
    });
}

void Earcup::start(const QString &task, QProcess *process, const QStringList &arguments, const QByteArray &input, const Finish &finish)
{
    const QString program = QStandardPaths::findExecutable(u"earcup"_s);
    if (program.isEmpty()) {
        delete process;
        fail(u"not_installed"_s, QString());
        return;
    }
    m_process = process;
    m_task = task;
    // Errors are in the JSON too.
    process->setStandardErrorFile(QProcess::nullDevice());
    connect(process, &QProcess::finished, this, [this, process, finish] {
        const QByteArray output = process->readAllStandardOutput();
        process->deleteLater();
        m_process.clear();
        finish(output);
    });
    connect(process, &QProcess::errorOccurred, this, [this, process](QProcess::ProcessError error) {
        // After the others `finished` comes too.
        if (error == QProcess::FailedToStart) {
            process->deleteLater();
            m_process.clear();
            fail(u"not_installed"_s, process->errorString());
        }
    });
    process->start(program, arguments);
    process->write(input);
    process->closeWriteChannel();
    // Otherwise it's only written when the event loop gets to it, and with OK the page is gone by then.
    while (process->bytesToWrite() > 0 && process->waitForBytesWritten(5000)) { }
    Q_EMIT changed();
}

void Earcup::finishReading(const QByteArray &output)
{
    const QJsonObject answer = QJsonDocument::fromJson(output).object();
    const QJsonObject error = answer["error"_L1].toObject();
    if (!error.isEmpty()) {
        m_devices.clear();
        const QJsonArray devices = error["devices"_L1].toArray();
        for (const QJsonValue &device : devices) {
            m_devices << device.toString();
        }
        // The one that was picked may have gone, and another one come.
        m_device.clear();
        fail(error["kind"_L1].toString(), error["message"_L1].toString());
        return;
    }
    if (!isUsable(answer)) {
        fail(u"unreadable"_s, QString());
        return;
    }
    show(answer);
}

void Earcup::finishApplying(const QByteArray &output)
{
    // If it makes no sense, some of them may have been made. The next reading tells which.
    QJsonObject report = parse(output, "applied"_L1);
    const QJsonObject status = report.take("status"_L1).toObject();
    if (report.value("applied"_L1).isArray()) {
        QSet<QString> unfinished;
        for (const auto list : {"failed"_L1, "not_tried"_L1}) {
            const QJsonArray settings = report.value(list).toArray();
            for (const QJsonValue &setting : settings) {
                unfinished << setting["setting"_L1].toString();
            }
        }
        const QStringList paths = m_changes.keys();
        for (const QString &path : paths) {
            if (!unfinished.contains(path.section(u'.', 0, 0))) {
                m_changes.remove(path);
            }
        }
    }
    setOutcome(report);
    if (isUsable(status)) {
        show(status);
    } else {
        startReading();
        Q_EMIT changesChanged();
    }
}

void Earcup::finishBackingUp(const QByteArray &output)
{
    const QJsonObject report = parse(output, "file"_L1);
    setOutcome(report);
    if (report.contains("error"_L1)) {
        startReading();
    } else {
        Q_EMIT changed();
    }
}

void Earcup::finishComparing(const QByteArray &output)
{
    const QJsonObject report = parse(output, "changes"_L1);
    const QString kind = report["error"_L1]["kind"_L1].toString();
    // Something is wrong with the headphones, not with the backup.
    if (kind == "not_connected"_L1 || kind == "connection_lost"_L1 || kind == "unsupported"_L1) {
        setOutcome(report);
        startReading();
    } else {
        setComparison(report);
        Q_EMIT changed();
    }
}

void Earcup::finishRestoring(const QByteArray &output)
{
    setOutcome(parse(output, "restored"_L1));
    // Its answer doesn't have the settings.
    startReading();
}

/// Takes a new reading. What was changed and is that way now, isn't a change any more.
void Earcup::show(const QJsonObject &status)
{
    m_status = status;
    m_errorKind.clear();
    m_errorMessage.clear();
    m_devices.clear();
    if (m_changesFor != m_status.value("device"_L1).toString()) {
        m_changes = {};
    }
    dropImpossibleChanges();
    Q_EMIT changed();
    Q_EMIT changesChanged();
}

void Earcup::fail(const QString &kind, const QString &message)
{
    m_status = {};
    m_errorKind = kind;
    m_errorMessage = message;
    Q_EMIT changed();
}

void Earcup::setOutcome(const QJsonObject &outcome)
{
    QJsonObject next = outcome;
    if (!next.isEmpty()) {
        next["task"_L1] = m_task;
    }
    if (m_outcome != next) {
        m_outcome = next;
        Q_EMIT outcomeChanged();
    }
}

void Earcup::setComparison(const QJsonObject &comparison)
{
    if (m_comparison != comparison) {
        m_comparison = comparison;
        Q_EMIT comparisonChanged();
    }
}

/// Drops what is no change, and what `earcup apply` would refuse because of another setting.
void Earcup::dropImpossibleChanges()
{
    const QJsonObject settings = m_status.value("settings"_L1).toObject();
    const auto drop = [this](const auto &isDropped) {
        const QStringList paths = m_changes.keys();
        for (const QString &path : paths) {
            if (isDropped(path)) {
                m_changes.remove(path);
            }
        }
    };
    const auto wanted = [this, &settings](const QString &path) {
        return m_changes.contains(path) ? m_changes.value(path) : at(settings, path);
    };

    drop([this, &settings](const QString &path) {
        const QJsonValue now = at(settings, path);
        return now.isUndefined() || now == m_changes.value(path);
    });
    if (wanted(u"noise_control.mode"_s) != "ambient sound"_L1) {
        m_changes.remove("noise_control.ambient_level"_L1);
        m_changes.remove("noise_control.focus_on_voice"_L1);
    }
    // The headset only tells the levels of the preset in use.
    const QJsonArray withLevels = m_status.value("options"_L1)["equalizer"_L1]["presets_with_levels"_L1].toArray();
    if (m_changes.contains("equalizer.preset"_L1) || !withLevels.contains(at(settings, u"equalizer.preset"_s))) {
        drop([](const QString &path) {
            return path == "equalizer.clear_bass"_L1 || path.startsWith("equalizer.bands."_L1);
        });
    }
    // Switching the panel off sets it to none.
    if (wanted(u"touch_panel"_s) == false) {
        m_changes.remove("voice_assistant"_L1);
    }
}

/// The changes in the shape of `settings`, which is what `earcup apply` takes.
QJsonObject Earcup::request() const
{
    QJsonObject request;
    for (auto change = m_changes.begin(); change != m_changes.end(); ++change) {
        const QStringList keys = change.key().split(u'.');
        if (keys.size() == 1) {
            request[keys[0]] = change.value();
            continue;
        }
        QJsonObject group = request.value(keys[0]).toObject();
        if (keys[1] == "bands"_L1) {
            QJsonArray bands = group.value("bands"_L1).toArray();
            bands << QJsonObject{{u"hz"_s, keys[2].toInt()}, {u"level"_s, change.value()}};
            group["bands"_L1] = bands;
        } else {
            group[keys[1]] = change.value();
        }
        request[keys[0]] = group;
    }
    return request;
}

#include "moc_earcup.cpp"
