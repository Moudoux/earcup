#include "earcup.h"

#include <QJsonArray>
#include <QJsonDocument>
#include <QStandardPaths>

using namespace Qt::StringLiterals;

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

void Earcup::read()
{
    if (isBusy()) {
        return;
    }
    const QString program = QStandardPaths::findExecutable(u"earcup"_s);
    if (program.isEmpty()) {
        fail(u"not_installed"_s, QString());
        return;
    }
    QStringList arguments{u"status"_s, u"--json"_s};
    if (!m_device.isEmpty()) {
        arguments << u"--device"_s << m_device;
    }

    // Reading may be stopped halfway, which is what QProcess does when the page is closed.
    auto process = new QProcess(this);
    m_process = process;
    // Errors are in the JSON too.
    process->setStandardErrorFile(QProcess::nullDevice());
    connect(process, &QProcess::finished, this, [this, process] {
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
    process->start(program, arguments, QIODevice::ReadOnly);
    Q_EMIT changed();
}

void Earcup::choose(const QString &device)
{
    m_device = device;
    read();
}

void Earcup::finish(const QByteArray &output)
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
    // An earcup from before `options` can't be used either.
    if (!answer["settings"_L1].isObject() || !answer["options"_L1].isObject()) {
        fail(u"unreadable"_s, QString());
        return;
    }
    m_status = answer;
    m_errorKind.clear();
    m_errorMessage.clear();
    m_devices.clear();
    Q_EMIT changed();
}

void Earcup::fail(const QString &kind, const QString &message)
{
    m_status = {};
    m_errorKind = kind;
    m_errorMessage = message;
    Q_EMIT changed();
}

#include "moc_earcup.cpp"
