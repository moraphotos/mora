import { useState } from "react";
import { Film, LayoutGrid, X } from "lucide-react";
import { api, apiBlob, downloadBlob } from "../api";
import { useI18n } from "../i18n";
import { DarkroomCatalog, activeStages, defaultStages, prettyStock } from "../darkroom";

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
          `已装入一卷 ${prettyStock(s)}，${r.affected.toLocaleString(locale)} 张照片生成了虚拟副本`,
          `Loaded a roll of ${prettyStock(s)} · ${r.affected.toLocaleString(locale)} virtual copies created`,
        ),
      );
      onDone();
    } catch (e) {
      onToast(tr(`装卷失败：${(e as Error).message}`, `Roll failed: ${(e as Error).message}`));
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
    <div className="mora-mutate relative flex items-center gap-1.5">
      <button
        disabled={!!busy}
        onClick={() => setOpen((v) => !v)}
        className="inline-flex items-center gap-1.5 rounded-xl border border-hairline bg-[#171826] px-3.5 py-2 text-xs font-medium text-white transition hover:bg-[#262838] disabled:opacity-50 dark:bg-surface-2 dark:text-ink dark:hover:bg-hover"
      >
        <Film className="h-3.5 w-3.5 text-[#FFA563]" />
        {busy === "roll" ? tr("装卷中…", "Loading film…") : tr("装一卷胶片", "Load a Roll of Film")}
      </button>
      <button
        disabled={!!busy}
        onClick={contactSheet}
        className="inline-flex items-center gap-1.5 rounded-xl border border-hairline bg-surface px-3 py-2 text-xs font-medium text-ink transition hover:bg-hover disabled:opacity-50"
      >
        <LayoutGrid className="h-3.5 w-3.5" />
        {busy === "sheet" ? tr("冲印中…", "Printing…") : tr("35mm 样张", "35mm Contact Sheet")}
      </button>

      {open && (
        <div className="absolute left-0 top-11 z-40 grid w-[420px] grid-cols-2 gap-1 rounded-2xl border border-hairline bg-surface p-2 text-ink shadow-xl">
          <div className="col-span-2 px-1.5 pb-1 text-[10.5px] text-ink-3">
            {tr("整趟旅行装同一卷胶片，每一张都会生成虚拟副本", "One film stock for the whole roll — every frame becomes a virtual copy")}
          </div>
          {catalog.stocks.map((o) => (
            <button
              key={o.value}
              onClick={() => loadRoll(o.value)}
              className={`truncate rounded-lg px-2.5 py-1.5 text-left text-[11.5px] transition hover:bg-warm/15 ${o.value === stock ? "font-semibold text-warm" : "text-ink-2"}`}
            >
              {o.label}
            </button>
          ))}
        </div>
      )}

      {sheet && (
        <div className="fixed inset-0 z-[60] flex flex-col bg-black/90 p-6 text-white backdrop-blur" onClick={() => setSheet(null)}>
          <div className="mb-3 flex items-center justify-between text-xs" onClick={(e) => e.stopPropagation()}>
            <span className="font-semibold">
              {title} · {prettyStock(stock)} {tr("样张", "contact sheet")}
            </span>
            <div className="flex gap-2">
              <button onClick={() => downloadBlob(sheet.blob, `${title}_contact_sheet.webp`)} className="rounded-lg bg-white/10 px-3 py-1.5 hover:bg-white/20">
                {tr("下载", "Download")}
              </button>
              <button onClick={() => setSheet(null)} className="rounded-lg bg-white/10 p-1.5 hover:bg-white/20">
                <X className="h-4 w-4" />
              </button>
            </div>
          </div>
          <div className="flex min-h-0 flex-1 items-center justify-center">
            <img src={sheet.url} alt={tr("样张", "Contact sheet")} className="max-h-full max-w-full object-contain" onClick={(e) => e.stopPropagation()} />
          </div>
        </div>
      )}
    </div>
  );
}
