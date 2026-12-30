import { useEffect, useRef, useState, type RefObject } from "react";
import { BookOpen, Keyboard, MessageSquare, Power } from "lucide-react";
import type { HubClient } from "../../api/client";
import { Button } from "../../shared/ui/Button";
import { SettingsDialog } from "../../shared/ui/SettingsDialog";
import type { Theme } from "../../state/useAppearance";
import { useWorkspaceStore } from "../../state/useWorkspaceStore";
import { AppearanceSwitch } from "../AppearanceSwitch";
import { ShortcutsModal } from "../ShortcutsModal";

function HubEnvironment({ client }: { client: HubClient }) {
  const [status, setStatus] = useState("Checking…");
  const [identity, setIdentity] = useState<{ version: string; revision?: string } | null>(null);
  useEffect(() => {
    const controller = new AbortController();
    client.remoteMcpStatus(controller.signal).then(value => {
      if (!controller.signal.aborted) setStatus(value);
    }).catch(() => { if (!controller.signal.aborted) setStatus("Unknown"); });
    client.health(controller.signal).then(value => {
      if (!controller.signal.aborted && value.version) {
        setIdentity({ version: value.version, revision: value.revision });
      }
    }).catch(() => { if (!controller.signal.aborted) setIdentity(null); });
    return () => controller.abort();
  }, [client]);
  const build = identity && `Hub ${identity.version}${identity.revision ? ` · ${identity.revision.slice(0, 7)}` : ""}`;
  return (
    <div className="settings-environment" role="status">
      {build && (
        <div className="settings-environment-version" title={identity?.revision ? `Revision ${identity.revision}` : undefined}>
          {build}
        </div>
      )}
      <div>Remote MCP · {status}</div>
    </div>
  );
}

export function BrowserPreferences({ theme, onChangeTheme, client, onClose, returnFocus, onDisconnect, disconnectPending }: {
  theme: Theme;
  onChangeTheme: (theme: Theme) => void;
  client: HubClient | null;
  onClose: () => void;
  returnFocus: RefObject<HTMLButtonElement | null>;
  onDisconnect: () => void;
  disconnectPending: boolean;
}) {
  const open = useWorkspaceStore(s => s.openOverlay);
  const shortcuts = useRef<HTMLButtonElement>(null);
  const [showKeys, setShowKeys] = useState(false);
  return (
    <SettingsDialog label="Preferences" onClose={onClose} returnFocus={returnFocus}
      description="Local browser settings and current Hub session details.">
      <div className="settings-detail browser-preferences">
        <div className="preference-row">
          <div className="preference-copy">
            <strong>Appearance</strong>
            <span className="preference-desc">Choose light, dark, or match your system theme.</span>
          </div>
          <AppearanceSwitch theme={theme} onChangeTheme={onChangeTheme} />
        </div>
        <div className="preference-row">
          <div className="preference-copy">
            <strong>Keyboard shortcuts</strong>
            <span className="preference-desc">Navigate tasks, switch views, and open drawers from the keyboard.</span>
          </div>
          <div className="preference-control">
            <Button ref={shortcuts} size="sm" onClick={() => setShowKeys(true)}>
              <Keyboard size={15} aria-hidden />Keyboard shortcuts
            </Button>
            <kbd className="kbd">?</kbd>
          </div>
        </div>
        <div className="preference-row mobile-drawer-item">
          <Button size="sm" onClick={() => open("documents")}><BookOpen size={14} aria-hidden />Board &amp; Memory</Button>
          <Button size="sm" onClick={() => open("chat")}><MessageSquare size={14} aria-hidden />Space Chat</Button>
        </div>
        <div className="preference-row">
          <div className="preference-copy">
            <strong>Hub connection</strong>
            {client?.remoteMcpStatus ? <HubEnvironment client={client} /> : (
              <span className="preference-desc">Sign out of this Hub session on this browser.</span>
            )}
          </div>
          <Button size="sm" disabled={disconnectPending} onClick={onDisconnect}>
            <Power size={14} aria-hidden />Disconnect
          </Button>
        </div>
      </div>
      <ShortcutsModal open={showKeys} nested onClose={() => setShowKeys(false)} returnFocusRef={shortcuts} />
    </SettingsDialog>
  );
}
