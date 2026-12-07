import { Button, Dialog } from "@pudding/ui";
import { useT } from "../i18n";
import "./AiSetupWelcome.css";

export function AiSetupWelcome({
  open,
  onStart,
}: {
  open: boolean;
  onStart(): void;
}) {
  const t = useT();
  return (
    <Dialog
      compact
      className="ai-setup-welcome"
      title={t.aiSetup.welcomeTitle}
      open={open}
      dismissible={false}
      onClose={() => {}}
      footer={
        <>
          <Button variant="primary" onClick={onStart}>
            {t.aiSetup.start}
          </Button>
        </>
      }
    >
      <p>{t.aiSetup.welcomeText}</p>
      <p>{t.aiSetup.welcomePrepare}</p>
    </Dialog>
  );
}
