#pragma once

#include <QJsonObject>
#include <QObject>
#include <QPointer>
#include <QProcess>
#include <QStringList>

/// Runs the `earcup` program and keeps what it said. All that is known about the protocol is in
/// that program.
class Earcup : public QObject
{
    Q_OBJECT

    /// What `earcup status --json` printed last. Empty until the first reading.
    Q_PROPERTY(QJsonObject status READ status NOTIFY changed)
    /// Why the last reading failed, or empty: a kind of earcup's own (docs/PLAN.md, section 7),
    /// `not_installed`, or `unreadable` if the answer makes no sense.
    Q_PROPERTY(QString errorKind READ errorKind NOTIFY changed)
    Q_PROPERTY(QString errorMessage READ errorMessage NOTIFY changed)
    /// The addresses to choose from, if several are connected.
    Q_PROPERTY(QStringList devices READ devices NOTIFY changed)
    Q_PROPERTY(bool busy READ isBusy NOTIFY changed)

public:
    explicit Earcup(QObject *parent = nullptr);

    QJsonObject status() const;
    QString errorKind() const;
    QString errorMessage() const;
    QStringList devices() const;
    bool isBusy() const;

    /// Reads the settings in the background. Does nothing while it's busy.
    Q_INVOKABLE void read();
    /// Picks one of `devices`, and reads it.
    Q_INVOKABLE void choose(const QString &device);

Q_SIGNALS:
    void changed();

private:
    void finish(const QByteArray &output);
    void fail(const QString &kind, const QString &message);

    QJsonObject m_status;
    QString m_errorKind;
    QString m_errorMessage;
    QStringList m_devices;
    QString m_device;
    QPointer<QProcess> m_process;
};
