import type { ConsoleState } from "./main";
export function CommandPalette({
  t,
  snap,
  select,
  palette,
  query,
  search,
  links,
  go,
  probe,
}: ConsoleState) {
  const commands = [
    ...links,
    ["probe", t("一键探测", "Probe all")],
    ...snap.threads.map((r) => [
      "/threads/" + r.thread,
      [r.title, r.state, r.thread].filter(Boolean).join(" · "),
    ]),
  ].filter(([, name]) => name.toLowerCase().includes(query.toLowerCase()));
  const jump = (dest: string) => {
    palette.current?.close();
    if (dest === "probe") {
      go("/switchboard");
      probe();
      return;
    }
    if (dest.startsWith("/threads/")) select(dest.slice(9));
    go(dest);
  };
  return (
    <dialog className="palette" ref={palette}>
      <input
        autoFocus
        aria-label="Quick switch"
        value={query}
        onChange={(e) => search(e.target.value)}
        placeholder={t("搜索页面、会话或探测", "Find a view, thread or probe")}
        onKeyDown={(e) => {
          if (
            e.key === "Enter" &&
            !e.nativeEvent.isComposing &&
            commands.length
          )
            jump(commands[0][0]);
        }}
      />
      {commands.map(([dest, name]) => (
        <button key={dest} onClick={() => jump(dest)}>
          {name}
        </button>
      ))}
      <button onClick={() => palette.current?.close()}>Esc</button>
    </dialog>
  );
}
