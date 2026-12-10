import { useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { Film, LayoutGrid, X } from "lucide-react";
import { api, apiBlob, downloadBlob } from "../api";
import { useI18n } from "../i18n";
import { DarkroomCatalog, activeStages, defaultStages, prettyStock } from "../darkroom";
import { useDismiss, usePresence } from "../ui";

type Target = { trip_folder: string; vault_id?: string } | { album_id: string };

/** "Load a Roll of Film": one stock across a whole trip/album as Virtual Copies, plus a 35mm contact sheet. */
export function RollOfFilm({
  target,
  title,
  catalog,
  onToast,
  onDone,
}: {
  target: Target;
  title: string;
  catalog: DarkroomCatalog;
  onToast: (msg: string) => void;
  onDone: () => void;
}) {
  const { tr, locale } = useI18n();
  const [open, setOpen] = useState(false);
  const [stock, setStock] = useState("kodak_portra_400");
  const [busy, setBusy] = useState<"roll" | "sheet" | null>(null);
  const [sheet, setSheet] = useState<{ url: string; blob: Blob } | null>(null);
  const ref = useRef<HTMLDivElement | null>(null);
  const isAlbum = "album_id" in target;
  useDismiss(ref, open, () => setOpen(false));
  // The contact sheet fades out with its last image; Esc closes it too.
  const sheetPresence = usePresence(!!sheet, 140);
  const lastSheet = useRef(sheet);
  if (sheet) lastSheet.current = sheet;
  const shownSheet = sheet ?? (sheetPresence.mounted ? lastSheet.current : null);
  useEffect(() => {
    if (!sheet) return;
    const onKey = (e: KeyboardEvent) => e.key === "Escape" && setSheet(null);
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [sheet]);

  const stages = () => activeStages(defaultStages(catalog, stock));

  async function loadRoll(s: string) {
    setStock(s);
    setOpen(false);
    setBusy("roll");
    try {
      const r = await api<{ affected: number }>("/assets/batch", {
        body: {
          action: "apply_recipe",
          ...target,
          stages: activeStages(defaultStages(catalog, s)),
          create_virtual_copy: true,
          name: prettyStock(s).replace(/^(Kodak|Fuji) /, ""),
        },
      });
      onToast(
        tr(
          `已为 ${r.affected.toLocaleString(locale)} 张照片应用 ${prettyStock(s)} 胶片风格（原片已保留）`,
          `Applied ${prettyStock(s)} to ${r.affected.toLocaleString(locale)} photos (originals kept)`,
        ),
      );
      onDone();
    } catch (e) {
      onToast(tr(`套用胶片失败：${(e as Error).message}`, `Roll failed: ${(e as Error).message}`));
    } finally {
      setBusy(null);
    }
  }

  async function contactSheet() {
    setBusy("sheet");
    try {
      const r = await apiBlob("/darkroom/contact-sheet", { mode: "roll", ...target, stages: stages(), title });
      setSheet((prev) => {
        if (prev) URL.revokeObjectURL(prev.url);
        return { url: r.url, blob: r.blob };
      });
    } catch (e) {
      onToast(tr(`印样张失败：${(e as Error).message}`, `Contact sheet failed: ${(e as Error).message}`));
    } finally {
      setBusy(null);
    }
  }

  return (
    <div ref={ref} className="mora-mutate relative flex items-center gap-1.5">
      <button
        disabled={!!busy}
        onClick={() => setOpen((v) => !v)}
        className="inline-flex items-center gap-1.5 rounded-lg border border-hairline bg-surface px-3 py-2 text-xs font-medium text-ink transition hover:bg-hover active:scale-[0.98] disabled:opacity-50"
      >
        <Film className="h-3.5 w-3.5 text-warm" />
        {busy === "roll" ? tr("应用中…", "Applying…") : tr("套用胶片", "Film Roll")}
      </button>
      <button
        disabled={!!busy}
        onClick={contactSheet}
        className="inline-flex items-center gap-1.5 rounded-lg border border-hairline bg-surface px-3 py-2 text-xs font-medium text-ink transition hover:bg-hover active:scale-[0.98] disabled:opacity-50"
      >
        <LayoutGrid className="h-3.5 w-3.5" />
        {busy === "sheet" ? tr("生成中…", "Printing…") : tr("35mm 样张", "Contact Sheet")}
      </button>

      {open && (
        <div className="mora-popover absolute right-0 top-11 z-40 grid w-[min(400px,calc(100vw-2rem))] grid-cols-1 gap-1 rounded-xl border border-hairline bg-surface p-2 text-ink shadow-xl sm:grid-cols-2">
          <div className="px-1.5 pb-1 text-[11px] text-ink-3 sm:col-span-2">
            {isAlbum
              ? tr("为当前相册套用同一胶片风格，保留原片不变", "Apply one film stock to this album while keeping originals untouched")
              : tr("为本次旅行套用同一胶片风格，保留原片不变", "Apply one film stock to this trip while keeping originals untouched")}
          </div>
          {catalog.stocks.map((o) => (
            <button
              key={o.value}
              onClick={() => loadRoll(o.value)}
              className={`truncate rounded-lg px-2.5 py-1.5 text-left text-xs transition hover:bg-warm/15 ${o.value === stock ? "font-semibold text-warm" : "text-ink-2"}`}
            >
              {o.label}
            </button>
          ))}
        </div>
      )}

      {/* Portal: inside the albums "More" popover a `fixed` layer would anchor to the popover's transform. */}
      {shownSheet &&
        createPortal(
        <div data-layer data-state={sheetPresence.state} className="mora-backdrop fixed inset-0 z-[60] flex flex-col bg-black/90 p-6 text-white backdrop-blur" onClick={() => setSheet(null)}>
          <div className="mb-3 flex items-center justify-between text-xs" onClick={(e) => e.stopPropagation()}>
            <span className="font-semibold">
              {title} · {prettyStock(stock)} {tr("样张", "contact sheet")}
            </span>
            <div className="flex gap-2">
              <button onClick={() => downloadBlob(shownSheet.blob, `${title}_contact_sheet.webp`)} className="rounded-lg bg-white/10 px-3 py-1.5 transition hover:bg-white/20">
                {tr("下载", "Download")}
              </button>
              <button onClick={() => setSheet(null)} className="rounded-lg bg-white/10 p-1.5 transition hover:bg-white/20">
                <X className="h-4 w-4" />
              </button>
            </div>
          </div>
          <div className="flex min-h-0 flex-1 items-center justify-center">
            <img src={shownSheet.url} alt={tr("样张", "Contact sheet")} className="max-h-full max-w-full object-contain" onClick={(e) => e.stopPropagation()} />
          </div>
        </div>,
          document.body
        )}
    </div>
  );
}
