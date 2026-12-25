import { useState } from "react";
export function Picker({
  value,
  choices,
  onChange,
  label,
}: {
  value: string;
  choices: string[];
  onChange: (s: string) => void;
  label: string;
}) {
  const [open, set] = useState(false);
  const [q, search] = useState("");
  return (
    <div
      className="picker"
      onBlur={(e) => {
        if (!e.currentTarget.contains(e.relatedTarget)) set(false);
      }}
      onKeyDown={(e) => {
        if (e.key === "Escape") set(false);
      }}
    >
      <button
        type="button"
        aria-expanded={open}
        onClick={() => {
          set(!open);
          search("");
        }}
      >
        {value || label} <span>⌄</span>
      </button>
      {open && (
        <div className="menu">
          {choices.length > 5 && (
            <input
              autoFocus
              aria-label={label}
              value={q}
              onChange={(e) => search(e.target.value)}
            />
          )}{" "}
          {choices
            .filter((s) => s.toLowerCase().includes(q.toLowerCase()))
            .map((s) => (
              <button
                type="button"
                key={s}
                onClick={() => {
                  onChange(s);
                  set(false);
                }}
              >
                {s}
              </button>
            ))}
        </div>
      )}
    </div>
  );
}
