import { useState } from "react";
import { Film, LayoutGrid, X } from "lucide-react";
import { api, apiBlob, downloadBlob } from "../api";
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
      onToast(`装入一卷 ${prettyStock(s)} · ${r.affected} 张生成虚拟副本`);
      onDone();
    } catch (e) {
      onToast(`Roll failed: ${(e as Error).message}`);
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
      onToast(`Contact sheet failed: ${(e as Error).message}`);
    } finally {
      setBusy(null);
    }
  }

  return (
    <div className="mora-mutate relative flex items-center gap-1.5">
      <button
        disabled={!!busy}
        onClick={() => setOpen((v) => !v)}
        className="inline-flex items-center gap-1.5 rounded-xl bg-[#171826] px-3.5 py-2 text-xs font-medium text-white transition hover:bg-neutral-800 disabled:opacity-50"
      >
        <Film className="h-3.5 w-3.5 text-[#FFA563]" />
        {busy === "roll" ? "Loading film…" : "Load a Roll of Film"}
      </button>
      <button
        disabled={!!busy}
        onClick={contactSheet}
        className="inline-flex items-center gap-1.5 rounded-xl border border-black/10 bg-white px-3 py-2 text-xs font-medium transition hover:bg-neutral-50 disabled:opacity-50"
      >
        <LayoutGrid className="h-3.5 w-3.5" />
        {busy === "sheet" ? "Printing…" : "35mm Contact Sheet"}
      </button>

      {open && (
        <div className="absolute left-0 top-11 z-40 grid w-[420px] grid-cols-2 gap-1 rounded-2xl border border-black/8 bg-white p-2 shadow-xl">
          <div className="col-span-2 px-1.5 pb-1 text-[10.5px] text-neutral-500">整趟旅行装一卷胶片 · every frame becomes a Virtual Copy</div>
          {catalog.stocks.map((o) => (
            <button
              key={o.value}
              onClick={() => loadRoll(o.value)}
              className={`truncate rounded-lg px-2.5 py-1.5 text-left text-[11.5px] transition hover:bg-[#FFA563]/15 ${o.value === stock ? "font-semibold text-[#9C4A0B]" : "text-neutral-700"}`}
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
              {title} · {prettyStock(stock)} contact sheet
            </span>
            <div className="flex gap-2">
              <button onClick={() => downloadBlob(sheet.blob, `${title}_contact_sheet.webp`)} className="rounded-lg bg-white/10 px-3 py-1.5 hover:bg-white/20">
                Download
              </button>
              <button onClick={() => setSheet(null)} className="rounded-lg bg-white/10 p-1.5 hover:bg-white/20">
                <X className="h-4 w-4" />
              </button>
            </div>
          </div>
          <div className="flex min-h-0 flex-1 items-center justify-center">
            <img src={sheet.url} alt="Contact sheet" className="max-h-full max-w-full object-contain" onClick={(e) => e.stopPropagation()} />
          </div>
        </div>
      )}
    </div>
  );
}
