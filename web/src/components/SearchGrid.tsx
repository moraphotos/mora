import { useLayoutEffect, useRef, useState } from "react";
import { media } from "../api";
import { TimelineItem } from "../types";
import { FadeImage } from "../ui";
import { PhotoSearch } from "./PhotoSearch";

interface SearchGridProps {
  items: TimelineItem[];
  search: PhotoSearch;
  onOpen: (ids: string[], index: number) => void;
}

// Keep relevance order and the existing card layout. Measure the responsive CSS grid
// so keyboard movement and the virtual window always agree on the number of columns.
export function SearchGrid({ items, search, onOpen }: SearchGridProps) {
  const { grid, focusInput } = search;
  const cards = useRef<HTMLDivElement>(null);
  const [layout, setLayout] = useState({ columns: 1, row: 0, first: 0, end: 1 });
  const [cursor, setCursor] = useState<number | null>(null);
  const { columns, row } = layout;
  const first = layout.first * columns < items.length ? layout.first : 0;
  const end = first + Math.max(1, layout.end - layout.first);

  useLayoutEffect(() => {
    const root = grid.current!;
    const list = cards.current!;
    const main = root.closest("main")!;
    let columns: number;
    let row: number;
    const updateWindow = () => {
      const top = main.getBoundingClientRect().top - root.getBoundingClientRect().top;
      const first = Math.max(0, Math.floor(top / row) - 1);
      const end = Math.ceil((top + main.clientHeight) / row) + 1;
      setLayout((prev) =>
        prev.columns === columns && prev.row === row && prev.first === first && prev.end === end ? prev : { columns, row, first, end }
      );
    };
    const measure = () => {
      const style = getComputedStyle(list);
      columns = style.gridTemplateColumns.split(" ").length;
      row = list.firstElementChild!.getBoundingClientRect().height + parseFloat(style.rowGap);
      updateWindow();
    };
    main.scrollTop = 0;
    setCursor(null);
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(main);
    observer.observe(main.firstElementChild!);
    observer.observe(list);
    main.addEventListener("scroll", updateWindow);
    return () => {
      observer.disconnect();
      main.removeEventListener("scroll", updateWindow);
    };
  }, [grid, items]);

  useLayoutEffect(() => {
    if (cursor === null) return;
    const card = document.getElementById(`result-${cursor}`);
    if (card) card.scrollIntoView({ block: "nearest" });
    else {
      const root = grid.current!;
      const main = root.closest("main")!;
      main.scrollTop += root.getBoundingClientRect().top - main.getBoundingClientRect().top + Math.floor(cursor / columns) * row;
    }
  }, [cursor, columns, row, grid]);

  function open(index: number) {
    grid.current?.blur();
    onOpen(
      items.map((item) => item.id),
      index
    );
  }

  return (
    <div
      ref={grid}
      role="listbox"
      tabIndex={0}
      aria-activedescendant={cursor === null ? undefined : `result-${cursor}`}
      className="relative outline-none"
      style={{ height: Math.ceil(items.length / columns) * row }}
      onFocus={() => setCursor(first * columns)}
      onBlur={() => setCursor(null)}
      onKeyDown={(e) => {
        const index = cursor ?? 0;
        const moves: Record<string, number> = { ArrowRight: 1, ArrowLeft: -1, ArrowDown: columns, ArrowUp: -columns };
        if (e.key in moves) {
          e.preventDefault();
          setCursor(Math.max(0, Math.min(items.length - 1, index + moves[e.key])));
        } else if (e.key === "Enter") {
          e.preventDefault();
          open(index);
        } else if (e.key === "Escape") {
          e.preventDefault();
          focusInput();
        }
      }}
    >
      <div
        ref={cards}
        className="absolute inset-x-0 grid grid-cols-2 gap-3 sm:grid-cols-3 md:grid-cols-4 xl:grid-cols-5"
        style={{ top: first * row }}
      >
        {items.slice(first * columns, end * columns).map((item, i) => {
          const index = first * columns + i;
          return (
            <div
              role="option"
              key={item.id}
              id={`result-${index}`}
              aria-selected={cursor === index}
              onClick={() => open(index)}
              className="group relative min-w-0 cursor-pointer overflow-hidden rounded-2xl border border-hairline bg-surface transition hover:-translate-y-0.5 hover:shadow-md aria-selected:ring-2 aria-selected:ring-accent"
            >
              <div className="aspect-[4/3] w-full overflow-hidden" style={{ backgroundColor: item.dominant_color ?? "var(--bg-surface-2)" }}>
                <FadeImage
                  src={media.thumb(item.id, 480)}
                  alt={item.original_filename}
                  className="h-full w-full object-cover transition-[transform,opacity] duration-300 group-hover:scale-[1.03]"
                />
              </div>
              <div className="flex items-center justify-between gap-2 bg-surface px-2.5 py-2 text-[11px] text-ink">
                <span className="min-w-0 truncate font-medium">{item.original_filename}</span>
                <span className="max-w-1/2 truncate text-ink-3">{item.camera_model}</span>
              </div>
            </div>
          );
        })}
      </div>
    </div>
  );
}
