import type { ReactNode } from "react";
import { Toggle } from "../../components/ui";

export function SettingsCard({
  title,
  icon,
  description,
  children,
}: {
  title: string;
  icon: ReactNode;
  description?: string;
  children: ReactNode;
}) {
  return (
    <section className="panel overflow-hidden">
      <div className="flex items-start gap-3 border-b border-white/[0.06] px-5 py-4">
        <div className="grid h-8 w-8 shrink-0 place-items-center rounded-lg border border-white/[0.07] bg-white/[0.035] text-paper/60">
          {icon}
        </div>
        <div>
          <h2 className="font-display text-[14px] font-semibold text-paper">{title}</h2>
          {description && <p className="mt-0.5 text-[11.5px] text-muted">{description}</p>}
        </div>
      </div>
      <div className="p-5">{children}</div>
    </section>
  );
}

export function SettingRow({
  title,
  description,
  checked,
  onChange,
}: {
  title: string;
  description: string;
  checked: boolean;
  onChange: (next: boolean) => void;
}) {
  return (
    <div className="flex items-center justify-between gap-6 py-3.5 first:pt-0 last:pb-0">
      <div className="min-w-0">
        <div className="text-[12.5px] font-medium text-paper/90">{title}</div>
        <div className="mt-0.5 text-[11.5px] leading-relaxed text-muted">{description}</div>
      </div>
      <Toggle checked={checked} onChange={onChange} label={title} />
    </div>
  );
}

export function AboutRow({ label, value, mono = false }: { label: string; value: string; mono?: boolean }) {
  return (
    <div className="flex items-start justify-between gap-4">
      <span className="w-[92px] shrink-0 text-muted">{label}</span>
      <span className={"min-w-0 flex-1 break-all text-right text-paper/70 " + (mono ? "font-mono text-[11px]" : "")}>
        {value}
      </span>
    </div>
  );
}
