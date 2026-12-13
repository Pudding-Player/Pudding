import { SearchField } from "@pudding/ui";
import { Badge } from "@pudding/ui";
import { useEffect, useRef, useState } from "react";
import { api } from "../../ipc/api";
import { pluginError, pluginCopy } from "../../ipc/plugin-display";
import { useMessage } from "@pudding/ui/overlay/Message";
import { Select } from "@pudding/ui/controls/Select";
import type {
  BridgeCatalog,
  BridgeMethod,
  BridgeMethodDetail,
} from "../../ipc/types";
import { SubpageHeader } from "../shell/SubpageHeader";
import "./BridgeApiExplorer.css";
import { useT, type Text } from "../../i18n";

const groups = (t: Text): Record<string, string> => ({
  lifecycle: t.bridge.statusDiag,
  settings: t.bridge.config,
  setting: t.bridge.configItems,
  command: t.bridge.commands,
  catalog: t.apiExplorer.catalog,
});
export function BridgeApiExplorer({
  providerId,
  providerName,
  onBack,
}: {
  providerId: string;
  providerName: string;
  onBack(): void;
}) {
  const t = useT();
  const [query, setQuery] = useState("");
  const [group, setGroup] = useState("");
  const [catalog, setCatalog] = useState<BridgeCatalog>();
  const [items, setItems] = useState<BridgeMethod[]>([]);
  const [selected, setSelected] = useState<BridgeMethodDetail>();
  const message = useMessage();
  const [busy, setBusy] = useState(true);
  const [unavailable, setUnavailable] = useState(false);
  const generation = useRef(0);
  const selectionGeneration = useRef(0);
  const root = useRef<HTMLDivElement>(null);
  const listScroll = useRef(0);
  useEffect(() => {
    const revision = ++generation.current;
    const timer = setTimeout(() => {
      setBusy(true);
      message.dismiss();
      void api
        .bridgeCatalog(providerId, query, group)
        .then((result) => {
          if (revision !== generation.current) return;
          setUnavailable(false);
          setCatalog(result);
          setItems(result.items ?? result.methods ?? []);
        })
        .catch(() => {
          if (revision !== generation.current) return;
          setItems([]);
          setCatalog(undefined);
          setUnavailable(true);
        })
        .finally(() => {
          if (revision === generation.current) setBusy(false);
        });
    }, 200);
    return () => {
      clearTimeout(timer);
      generation.current++;
    };
  }, [query, group, providerId]);
  const inspect = async (methodId: string) => {
    const revision = ++selectionGeneration.current;
    const scroller = root.current?.closest<HTMLElement>(".settings-content");
    listScroll.current = scroller?.scrollTop ?? 0;
    message.dismiss();
    try {
      const detail = await api.bridgeDescribe(providerId, methodId);
      if (revision === selectionGeneration.current) {
        setSelected(detail);
        requestAnimationFrame(() =>
          scroller?.scrollTo({ top: 0, behavior: "smooth" }),
        );
      }
    } catch (reason) {
      if (revision === selectionGeneration.current)
        message.error(pluginError(reason));
    }
  };
  const more = async () => {
    const revision = generation.current;
    if (catalog?.nextOffset == null) return;
    setBusy(true);
    try {
      const result = await api.bridgeCatalog(
        providerId,
        query,
        group,
        catalog.nextOffset,
      );
      if (revision !== generation.current) return;
      setCatalog(result);
      setItems((current) => [
        ...current,
        ...(result.items ?? result.methods ?? []),
      ]);
    } catch (reason) {
      if (revision === generation.current) message.error(pluginError(reason));
    } finally {
      if (revision === generation.current) setBusy(false);
    }
  };
  const guide = selected?.guide;
  return (
    <div className="bridge-api-explorer" ref={root}>
      <div className="bridge-api-navigation">
        <SubpageHeader
          title={
            selected?.displayName
              ? pluginCopy(selected.displayName)
              : providerName + " " + t.bridge.methodCatalog
          }
          onBack={() => {
            if (selected) {
              setSelected(undefined);
              selectionGeneration.current++;
              requestAnimationFrame(() =>
                root.current
                  ?.closest<HTMLElement>(".settings-content")
                  ?.scrollTo({ top: listScroll.current, behavior: "smooth" }),
              );
            } else onBack();
          }}
          actions={
            !selected && (
              <span className="muted">
                {catalog && Number.isFinite(catalog.total)
                  ? t.bridge.methodsCount(catalog.total)
                  : null}
              </span>
            )
          }
        />
        {!selected && (
          <div className="list-toolbar">
            <SearchField
              compact
              aria-label={t.bridge.searchMethods}
              placeholder={t.common.search}
              value={query}
              onChange={(event) => setQuery(event.target.value)}
            />
            <div className="bridge-api-group">
              <Select
                label={t.bridge.methodCategory}
                value={group}
                onChange={setGroup}
                options={[
                  { value: "", label: t.bridge.allCategories },
                  ...(catalog?.groups ?? []).map((entry) => ({
                    value: entry.id,
                    label: `${groups(t)[entry.id] ?? pluginCopy(entry.id)} (${entry.count})`,
                  })),
                ]}
              />
            </div>
          </div>
        )}
      </div>

      {selected ? (
        <article className="bridge-api-detail">
          <header>
            <p>{pluginCopy(guide?.purpose ?? selected.summary)}</p>
            <Badge>
              {selected.callable ? t.bridge.available : t.bridge.unavailable}
            </Badge>
            {selected.unavailableReason && (
              <p className="muted">{pluginCopy(selected.unavailableReason)}</p>
            )}
          </header>
          {guide && (
            <>
              <section>
                <h3>{t.apiExplorer.purpose}</h3>
                <ul>
                  {guide.whenToUse.map((line) => (
                    <li key={line}>{pluginCopy(line)}</li>
                  ))}
                </ul>
              </section>
              <section>
                <h3>{t.apiExplorer.prerequisites}</h3>
                <ul>
                  {guide.preconditions.map((line) => (
                    <li key={line}>{pluginCopy(line)}</li>
                  ))}
                </ul>
              </section>
            </>
          )}
          <section>
            <h3>{t.apiExplorer.params}</h3>
            {Object.keys(selected.inputSchema?.properties ?? {}).length ? (
              <div className="bridge-api-table">
                <table>
                  <thead>
                    <tr>
                      <th>{t.apiExplorer.param}</th>
                      <th>{t.apiExplorer.type}</th>
                      <th>{t.apiExplorer.requiredCol}</th>
                      <th>{t.apiExplorer.effect}</th>
                    </tr>
                  </thead>
                  <tbody>
                    {Object.entries(selected.inputSchema.properties ?? {}).map(
                      ([name, schema]) => (
                        <tr key={name}>
                          <td>
                            <code>{name}</code>
                          </td>
                          <td>{schema.type ?? "—"}</td>
                          <td>
                            {selected.inputSchema.required?.includes(name)
                              ? t.bridge.yes
                              : t.bridge.no}
                          </td>
                          <td>{pluginCopy(schema.description ?? "—")}</td>
                        </tr>
                      ),
                    )}
                  </tbody>
                </table>
              </div>
            ) : (
              <p>{t.apiExplorer.noParams}</p>
            )}
            <details>
              <summary>{t.apiExplorer.paramsDetail}</summary>
              <code>{selected.methodId}</code>
              <pre>{JSON.stringify(selected.inputSchema, null, 2)}</pre>
            </details>
          </section>
          {guide && (
            <>
              <section>
                <h3>{t.apiExplorer.returns}</h3>
                <p>{pluginCopy(guide.resultMeaning)}</p>
                <p>{pluginCopy(guide.verification)}</p>
                <details>
                  <summary>{t.apiExplorer.returnShape}</summary>
                  <pre>{JSON.stringify(selected.outputSchema, null, 2)}</pre>
                </details>
              </section>
              <section>
                <h3>{t.apiExplorer.impact}</h3>
                <ul>
                  {guide.sideEffects.map((line) => (
                    <li key={line}>{pluginCopy(line)}</li>
                  ))}
                </ul>
                <p>{pluginCopy(guide.rollback)}</p>
              </section>
              <section>
                <h3>{t.apiExplorer.examples}</h3>
                {guide.examples.map((example, index) => (
                  <pre key={index}>
                    {JSON.stringify(
                      { methodId: selected.methodId, arguments: example },
                      null,
                      2,
                    )}
                  </pre>
                ))}
              </section>
              <footer className="muted">
                {t.apiExplorer.source(pluginCopy(guide.documentationSource))}
                {guide.sourceReference ? ` (${guide.sourceReference})` : ""}
              </footer>
            </>
          )}
          {selected.errors?.length ? (
            <details>
              <summary>{t.apiExplorer.errorCodes}</summary>
              <p style={{ display: "flex", flexWrap: "wrap", gap: 6 }}>
                {selected.errors.map((error, index) => (
                  <Badge
                    key={index}
                    style={{ whiteSpace: "normal", overflowWrap: "anywhere" }}
                  >
                    {error}
                  </Badge>
                ))}
              </p>
            </details>
          ) : null}
        </article>
      ) : (
        <>
          <div className="bridge-api-list">
            {items.map((item) => (
              <button
                key={item.methodId}
                className="bridge-api-row"
                onClick={() => void inspect(item.methodId)}
              >
                <span>
                  <strong>
                    {pluginCopy(item.displayName ?? item.methodId)}
                  </strong>
                  <p>{pluginCopy(item.summary)}</p>
                  {item.whenToUse?.[0] && (
                    <small className="bridge-api-use">
                      {t.apiExplorer.applies(pluginCopy(item.whenToUse[0]))}
                    </small>
                  )}
                </span>
                <Badge>
                  {item.callable
                    ? item.effect === "readOnly"
                      ? t.bridge.readOnly
                      : t.bridge.mutating
                    : t.bridge.unavailable}
                </Badge>
              </button>
            ))}
          </div>
          {!busy && !items.length && (
            <p className="empty-note">
              {unavailable
                ? t.apiExplorer.unavailable
                : t.apiExplorer.noneFound}
            </p>
          )}
          {busy && (
            <p className="bridge-api-status" role="status">
              <span className="bridge-api-spinner" aria-hidden="true" />
              {t.common.loading}
            </p>
          )}
          {catalog?.nextOffset != null && (
            <button
              className="secondary-action bridge-api-more"
              disabled={busy}
              onClick={() => void more()}
            >
              {t.apiExplorer.loadMore}
            </button>
          )}
        </>
      )}
    </div>
  );
}
