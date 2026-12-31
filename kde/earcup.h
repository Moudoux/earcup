#pragma once

#include <QJsonObject>
#include <QJsonValue>
#include <QObject>
#include <QPointer>
#include <QProcess>
#include <QStringList>
#include <QUrl>

#include <functional>

/// Runs the `earcup` program, and keeps what it said and what the user wants to change. All that is
/// known about the protocol is in that program.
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
    /// What it's busy with, or was last: `status`, `apply`, `backup`, `compare` or `restore`.
    Q_PROPERTY(QString task READ task NOTIFY changed)
    /// What the user picked and hasn't applied, by its path in the settings, such as
    /// `noise_control.mode`. The level of a band is `equalizer.bands.400`. It has a signal of its
    /// own, so that moving a slider doesn't make the page anew.
    Q_PROPERTY(QJsonObject changes READ changes NOTIFY changesChanged)
    /// What `earcup` said last about anything but reading, without `status`, and in `task` which of
    /// them it was. Its `error` can also be of the kind `unreadable`. Empty after Reset and Refresh.
    Q_PROPERTY(QJsonObject outcome READ outcome NOTIFY outcomeChanged)
    /// What `earcup restore --dry-run --json` said: what restoring that backup would change, or why
    /// it can't be compared. Empty until `compare` is done.
    Q_PROPERTY(QJsonObject comparison READ comparison NOTIFY comparisonChanged)

public:
    explicit Earcup(QObject *parent = nullptr);

    QJsonObject status() const;
    QString errorKind() const;
    QString errorMessage() const;
    QStringList devices() const;
    bool isBusy() const;
    QString task() const;
    QJsonObject changes() const;
    QJsonObject outcome() const;
    QJsonObject comparison() const;

    bool isRead() const;
    /// Whether there is something to apply, and headphones to apply it to.
    bool canApply() const;

    /// Reads the settings in the background. Does nothing while it's busy. What the user changed
    /// stays changed.
    Q_INVOKABLE void read();
    /// Picks one of `devices`, and reads it.
    Q_INVOKABLE void choose(const QString &device);
    /// Marks a setting as changed, or as not changed if it is that already. Sends nothing.
    Q_INVOKABLE void change(const QString &path, const QJsonValue &wanted);
    /// Saves what the headphones have now to a new file, also if this object is destroyed.
    Q_INVOKABLE void backUp();
    /// Compares the headphones with a backup, by default the newest. Changes nothing.
    Q_INVOKABLE void compare(const QUrl &file = {});
    /// Restores the backup of `comparison`, and drops what was changed on the page. Like `apply`, it
    /// finishes its work also if this object is destroyed.
    Q_INVOKABLE void restore();
    /// Goes back to what was read.
    void reset();
    /// Sends what was changed, in the background. `earcup` has all it needs when this returns, and
    /// finishes its work also if this object is destroyed.
    void apply();

Q_SIGNALS:
    void changed();
    void changesChanged();
    void outcomeChanged();
    void comparisonChanged();

private:
    using Finish = std::function<void(const QByteArray &output)>;

    void start(const QString &task, QProcess *process, const QStringList &arguments, const QByteArray &input, const Finish &finish);
    void startReading();
    void finishReading(const QByteArray &output);
    void finishApplying(const QByteArray &output);
    void finishBackingUp(const QByteArray &output);
    void finishComparing(const QByteArray &output);
    void finishRestoring(const QByteArray &output);
    void show(const QJsonObject &status);
    void fail(const QString &kind, const QString &message);
    void setOutcome(const QJsonObject &outcome);
    void setComparison(const QJsonObject &comparison);
    void dropImpossibleChanges();
    QJsonObject request() const;

    QJsonObject m_status;
    QString m_errorKind;
    QString m_errorMessage;
    QStringList m_devices;
    QString m_device;
    QJsonObject m_changes;
    /// The address of the headphones that `m_changes` is for.
    QString m_changesFor;
    QJsonObject m_outcome;
    QJsonObject m_comparison;
    QPointer<QProcess> m_process;
    QString m_task;
};
