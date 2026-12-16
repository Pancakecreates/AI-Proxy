import React, { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { Check, ChevronDown, Search } from "lucide-react";
import { useI18n } from "./i18n";

export interface SelectOption {
  value: string;
  label: React.ReactNode;
  hint?: React.ReactNode;
  disabled?: boolean;
}

interface SelectProps {
  value: string;
  onChange: (value: string) => void;
  options: SelectOption[];
  placeholder?: string;
  searchable?: boolean;
  searchPlaceholder?: string;
  emptyLabel?: string;
  ariaLabel?: string;
  className?: string;
  buttonClassName?: string;
  disabled?: boolean;
}

interface MenuPos {
  left: number;
  top: number;
  width: number;
  maxHeight: number;
  up: boolean;
}

const GAP = 4;
const VIEWPORT_PAD = 8;
const MAX_LIST_HEIGHT = 256;

export const Select: React.FC<SelectProps> = ({
  value,
  onChange,
  options,
  placeholder,
  searchable = false,
  searchPlaceholder,
  emptyLabel,
  ariaLabel,
  className = "",
  buttonClassName = "",
  disabled = false,
}) => {
  const { t } = useI18n();
  const resolvedPlaceholder = placeholder ?? t("Выбрать...");
  const resolvedSearchPlaceholder = searchPlaceholder ?? t("Поиск...");
  const resolvedEmptyLabel = emptyLabel ?? t("Ничего не найдено");
  const [open, setOpen] = useState(false);
  const [query, setQuery] = useState("");
  const [activeIndex, setActiveIndex] = useState(-1);
  const [menuPos, setMenuPos] = useState<MenuPos | null>(null);
  const rootRef = useRef<HTMLDivElement>(null);
  const buttonRef = useRef<HTMLButtonElement>(null);
  const menuRef = useRef<HTMLDivElement>(null);
  const searchRef = useRef<HTMLInputElement>(null);
  const listRef = useRef<HTMLDivElement>(null);
  const listId = useRef(`select-${Math.random().toString(36).slice(2, 9)}`);

  const selected = options.find((o) => o.value === value);

  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase();
    if (!q) return options;
    return options.filter((o) => {
      const label = typeof o.label === "string" ? o.label : o.value;
      const hint = typeof o.hint === "string" ? o.hint : "";
      return label.toLowerCase().includes(q) || hint.toLowerCase().includes(q);
    });
  }, [options, query]);

  // The menu lives in a body portal with fixed positioning: inside a scrollable
  // panel an absolutely positioned menu would stretch the panel's scroll height
  // or get clipped. Position is recomputed from the live button rect, so the
  // menu follows its anchor on scroll and flips upward when space runs out.
  const updatePosition = useCallback(() => {
    const btn = buttonRef.current;
    if (!btn) return;
    const rect = btn.getBoundingClientRect();
    const measured = menuRef.current?.offsetHeight ?? 0;
    const estimated = measured || Math.min(MAX_LIST_HEIGHT, filtered.length * 30 + (searchable ? 44 : 10));
    const width = Math.max(rect.width, 176);
    const left = Math.max(
      VIEWPORT_PAD,
      Math.min(rect.left, window.innerWidth - width - VIEWPORT_PAD),
    );
    const spaceBelow = window.innerHeight - rect.bottom - GAP - VIEWPORT_PAD;
    const spaceAbove = rect.top - GAP - VIEWPORT_PAD;
    const up = spaceBelow < estimated && spaceAbove > spaceBelow;
    const available = up ? spaceAbove : spaceBelow;
    const maxHeight = Math.max(120, Math.min(MAX_LIST_HEIGHT, available));
    const height = Math.min(estimated, maxHeight);
    const top = up
      ? Math.max(VIEWPORT_PAD, rect.top - GAP - height)
      : Math.min(rect.bottom + GAP, window.innerHeight - height - VIEWPORT_PAD);
    setMenuPos({ left, top, width, maxHeight, up });
  }, [filtered.length, searchable]);

  const close = () => {
    setOpen(false);
    setQuery("");
    setActiveIndex(-1);
    setMenuPos(null);
  };

  const openMenu = (focusSelected = true) => {
    setOpen(true);
    const idx = focusSelected ? filtered.findIndex((o) => o.value === value) : 0;
    setActiveIndex(idx >= 0 ? idx : 0);
  };

  const pick = (opt: SelectOption) => {
    if (opt.disabled) return;
    onChange(opt.value);
    close();
  };

  useLayoutEffect(() => {
    if (!open) return;
    updatePosition();
    const onScrollOrResize = () => updatePosition();
    window.addEventListener("resize", onScrollOrResize);
    window.addEventListener("scroll", onScrollOrResize, true);
    return () => {
      window.removeEventListener("resize", onScrollOrResize);
      window.removeEventListener("scroll", onScrollOrResize, true);
    };
  }, [open, updatePosition]);

  useEffect(() => {
    if (!open) return;
    const onPointerDown = (e: PointerEvent) => {
      const target = e.target as Node;
      if (rootRef.current?.contains(target)) return;
      if (menuRef.current?.contains(target)) return;
      close();
    };
    window.addEventListener("pointerdown", onPointerDown);
    return () => window.removeEventListener("pointerdown", onPointerDown);
  }, [open]);

  useEffect(() => {
    if (open && searchable) searchRef.current?.focus();
  }, [open, searchable]);

  useEffect(() => {
    if (!open || activeIndex < 0) return;
    listRef.current
      ?.querySelector(`[data-index="${activeIndex}"]`)
      ?.scrollIntoView({ block: "nearest" });
  }, [activeIndex, open]);

  const moveActive = (delta: number) => {
    if (filtered.length === 0) return;
    let i = activeIndex;
    for (let n = 0; n < filtered.length; n += 1) {
      i = (i + delta + filtered.length) % filtered.length;
      if (!filtered[i]?.disabled) break;
    }
    setActiveIndex(i);
  };

  const onButtonKeyDown = (e: React.KeyboardEvent) => {
    if (disabled) return;
    if (e.key === "ArrowDown" || e.key === "Enter" || e.key === " ") {
      e.preventDefault();
      open ? moveActive(1) : openMenu();
    } else if (e.key === "ArrowUp") {
      e.preventDefault();
      open ? moveActive(-1) : openMenu();
    } else if (e.key === "Escape" && open) {
      e.preventDefault();
      close();
    } else if (!open && e.key.length === 1 && !e.ctrlKey && !e.metaKey) {
      const idx = options.findIndex((o) => {
        const label = typeof o.label === "string" ? o.label : o.value;
        return label.toLowerCase().startsWith(e.key.toLowerCase());
      });
      const opt = options[idx];
      if (idx >= 0 && opt && !opt.disabled) onChange(opt.value);
    }
  };

  const onListKeyDown = (e: React.KeyboardEvent) => {
    if (e.key === "ArrowDown") {
      e.preventDefault();
      moveActive(1);
    } else if (e.key === "ArrowUp") {
      e.preventDefault();
      moveActive(-1);
    } else if (e.key === "Home") {
      e.preventDefault();
      setActiveIndex(0);
    } else if (e.key === "End") {
      e.preventDefault();
      setActiveIndex(filtered.length - 1);
    } else if (e.key === "Enter" || (e.key === " " && !(e.target instanceof HTMLInputElement))) {
      e.preventDefault();
      const opt = filtered[activeIndex];
      if (opt) pick(opt);
    } else if (e.key === "Escape") {
      e.preventDefault();
      close();
    }
  };

  const menu = open ? (
    <div
      ref={menuRef}
      id={listId.current}
      role="listbox"
      aria-label={ariaLabel}
      aria-activedescendant={activeIndex >= 0 ? `${listId.current}-opt-${activeIndex}` : undefined}
      style={{
        position: "fixed",
        left: menuPos?.left ?? -9999,
        top: menuPos?.top ?? 0,
        width: menuPos?.width,
        visibility: menuPos ? "visible" : "hidden",
      }}
      className="z-[100] overflow-hidden rounded-[8px] bg-[var(--bg-elevated)] shadow-[var(--shadow-popover)]"
    >
      {searchable && (
        <div className="border-b p-1.5">
          <div className="relative">
            <Search className="size-3.5 absolute left-2 top-1/2 -translate-y-1/2 text-[var(--fg-subtle)]" />
            <input
              ref={searchRef}
              value={query}
              onChange={(e) => {
                setQuery(e.target.value);
                setActiveIndex(0);
              }}
              placeholder={resolvedSearchPlaceholder}
              className="h-7 w-full rounded-[5px] border border-transparent bg-[var(--bg-subtle)] pl-7 pr-2 text-[12px] outline-none placeholder:text-[var(--fg-subtle)] focus:border-[var(--border-strong)]"
            />
          </div>
        </div>
      )}
      <div
        ref={listRef}
        className="overflow-y-auto p-1"
        style={{ maxHeight: menuPos?.maxHeight ?? MAX_LIST_HEIGHT }}
      >
        {filtered.length === 0 ? (
          <div className="px-2.5 py-3 text-center text-xs text-[var(--fg-subtle)]">{resolvedEmptyLabel}</div>
        ) : (
          filtered.map((o, i) => {
            const isSelected = o.value === value;
            const isActive = i === activeIndex;
            return (
              <div
                key={o.value}
                id={`${listId.current}-opt-${i}`}
                data-index={i}
                role="option"
                aria-selected={isSelected}
                aria-disabled={o.disabled || undefined}
                onPointerEnter={() => setActiveIndex(i)}
                onClick={() => pick(o)}
                className={`flex cursor-pointer items-center justify-between gap-2 rounded-[5px] px-2.5 py-1.5 text-[12px] transition-colors ${
                  o.disabled ? "cursor-not-allowed opacity-45" : ""
                } ${
                  isActive
                    ? "bg-[var(--bg-subtle)] text-[var(--fg)]"
                    : isSelected
                      ? "text-[var(--fg)]"
                      : "text-[var(--fg-muted)]"
                }`}
              >
                <span className="min-w-0">
                  <span className="block truncate font-medium">{o.label}</span>
                  {o.hint && (
                    <span className="block truncate text-[11px] text-[var(--fg-subtle)]">{o.hint}</span>
                  )}
                </span>
                {isSelected && <Check className="size-3.5 shrink-0 text-[var(--accent)]" />}
              </div>
            );
          })
        )}
      </div>
    </div>
  ) : null;

  return (
    <div ref={rootRef} className={`relative ${className}`} onKeyDown={onListKeyDown}>
      <button
        ref={buttonRef}
        type="button"
        disabled={disabled}
        aria-haspopup="listbox"
        aria-expanded={open}
        aria-label={ariaLabel}
        aria-controls={open ? listId.current : undefined}
        onClick={() => (open ? close() : openMenu())}
        onKeyDown={onButtonKeyDown}
        className={`inline-flex h-7.5 w-full cursor-pointer items-center justify-between gap-2 rounded-[6px] border border-transparent bg-[var(--bg-subtle)] px-2.5 text-[12px] text-[var(--fg)] transition-colors hover:bg-[var(--bg-hover)] disabled:cursor-not-allowed disabled:opacity-45 disabled:hover:bg-[var(--bg-subtle)] ${buttonClassName}`}
      >
        <span className={`truncate ${selected ? "" : "text-[var(--fg-subtle)]"}`}>
          {selected ? selected.label : resolvedPlaceholder}
        </span>
        <ChevronDown
          className={`size-3.5 shrink-0 text-[var(--fg-subtle)] transition-transform duration-150 ${open ? "rotate-180" : ""}`}
        />
      </button>

      {menu ? createPortal(menu, document.body) : null}
    </div>
  );
};
