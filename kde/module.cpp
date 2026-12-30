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
        // It only reads so far, so there is nothing to apply.
        setButtons(NoAdditionalButton);
    }

    Earcup *earcup() const
    {
        return m_earcup;
    }

    void load() override
    {
        KQuickConfigModule::load();
        m_earcup->read();
    }

private:
    Earcup *const m_earcup;
};

K_PLUGIN_CLASS_WITH_JSON(Module, "kcm_earcup.json")

#include "module.moc"
