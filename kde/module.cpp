#include "earcup.h"

#include <KPluginFactory>
#include <KQuickConfigModule>

/// The page in System Settings. Everything it shows is in `ui`.
class Module : public KQuickConfigModule
{
    Q_OBJECT
    Q_PROPERTY(Earcup *earcup READ earcup CONSTANT)

public:
    Module(QObject *parent, const KPluginMetaData &metaData)
        : KQuickConfigModule(parent, metaData)
        , m_earcup(new Earcup(this))
    {
        // No Default: Sony's defaults aren't known.
        setButtons(Apply);
        // The default is yes, but some changes interrupt the sound or drop the connection.
        setSupportsInstantApply(false);
        const auto update = [this] {
            setNeedsSave(m_earcup->canApply());
        };
        connect(m_earcup, &Earcup::changed, this, update);
        connect(m_earcup, &Earcup::changesChanged, this, update);
    }

    Earcup *earcup() const
    {
        return m_earcup;
    }

    /// When the page is opened, and for Reset, which goes back to what was read.
    void load() override
    {
        KQuickConfigModule::load();
        if (m_earcup->isRead()) {
            m_earcup->reset();
        } else {
            m_earcup->read();
        }
    }

    /// For Apply, and for OK, which closes the page at once.
    void save() override
    {
        KQuickConfigModule::save();
        m_earcup->apply();
    }

private:
    Earcup *const m_earcup;
};

K_PLUGIN_CLASS_WITH_JSON(Module, "kcm_earcup.json")

#include "module.moc"
