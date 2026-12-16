import { RotateCcw } from 'lucide-react';
import { useRef } from 'react';
import { useTranslation } from 'react-i18next';
import { Button } from '@/components/ui/button';
import type { Tone } from '@/lib/api/types';
import { cn } from '@/lib/utils/cn';

const SWEEP = 270; // degrees from lowest to highest
const DRAG_PX = 160; // pixels of vertical drag for the whole range
const STEP = 0.05;

type ToneKey = keyof Tone;

const KNOBS: { key: ToneKey; min: number }[] = [
  { key: 'warmth', min: -1 },
  { key: 'clarity', min: -1 },
  { key: 'air', min: -1 },
  { key: 'evenness', min: 0 },
];

function clamp(value: number, min: number) {
  return Math.round(Math.min(1, Math.max(min, value)) * 100) / 100;
}

/** Point on the knob's circle at `degrees` clockwise from straight up. */
function polar(degrees: number, radius: number) {
  const radians = ((degrees - 90) * Math.PI) / 180;
  return { x: 32 + radius * Math.cos(radians), y: 32 + radius * Math.sin(radians) };
}

function arc(from: number, to: number, radius: number) {
  const [a, b] = from <= to ? [from, to] : [to, from];
  const start = polar(a, radius);
  const end = polar(b, radius);
  return `M ${start.x} ${start.y} A ${radius} ${radius} 0 ${b - a > 180 ? 1 : 0} 1 ${end.x} ${end.y}`;
}

interface KnobProps {
  label: string;
  low: string;
  high: string;
  value: number;
  min: number;
  defaultValue: number;
  onChange: (value: number) => void;
}

/** A rotary knob: drag up or down, use the arrow keys, double-click to reset. */
function Knob({ label, low, high, value, min, defaultValue, onChange }: KnobProps) {
  const drag = useRef<{ y: number; value: number } | null>(null);
  const angle = (v: number) => -SWEEP / 2 + ((v - min) / (1 - min)) * SWEEP;
  const origin = angle(min < 0 ? 0 : min);
  const tip = polar(angle(value), 17);
  const shown =
    min < 0 ? `${value > 0 ? '+' : ''}${Math.round(value * 100)}` : `${Math.round(value * 100)}%`;

  return (
    <div className="flex flex-col items-center gap-1">
      <div
        role="slider"
        tabIndex={0}
        aria-label={label}
        aria-valuemin={min}
        aria-valuemax={1}
        aria-valuenow={value}
        aria-valuetext={`${label} ${shown}`}
        title={`${low} ← → ${high}`}
        className="cursor-ns-resize touch-none rounded-full outline-none focus-visible:ring-2 focus-visible:ring-accent"
        onPointerDown={(e) => {
          e.currentTarget.setPointerCapture(e.pointerId);
          drag.current = { y: e.clientY, value };
        }}
        onPointerMove={(e) => {
          if (!drag.current) return;
          const delta = ((drag.current.y - e.clientY) / DRAG_PX) * (1 - min);
          const next = clamp(drag.current.value + delta, min);
          if (next !== value) onChange(next);
        }}
        onPointerUp={() => {
          drag.current = null;
        }}
        onDoubleClick={() => onChange(defaultValue)}
        onKeyDown={(e) => {
          const moves: Record<string, number> = {
            ArrowUp: STEP,
            ArrowRight: STEP,
            ArrowDown: -STEP,
            ArrowLeft: -STEP,
            PageUp: STEP * 4,
            PageDown: -STEP * 4,
            Home: -2,
            End: 2,
          };
          if (!(e.key in moves)) return;
          e.preventDefault();
          onChange(clamp(value + moves[e.key], min));
        }}
      >
        <svg width="64" height="64" viewBox="0 0 64 64" aria-hidden="true">
          <path
            d={arc(-SWEEP / 2, SWEEP / 2, 26)}
            className="stroke-muted"
            strokeWidth="4"
            fill="none"
            strokeLinecap="round"
          />
          {value !== (min < 0 ? 0 : min) && (
            <path
              d={arc(origin, angle(value), 26)}
              className="stroke-accent"
              strokeWidth="4"
              fill="none"
              strokeLinecap="round"
            />
          )}
          <circle cx="32" cy="32" r="20" className="fill-card stroke-border" strokeWidth="1" />
          <line
            x1="32"
            y1="32"
            x2={tip.x}
            y2={tip.y}
            className="stroke-foreground"
            strokeWidth="2.5"
            strokeLinecap="round"
          />
        </svg>
      </div>
      <span className="text-sm font-medium">{label}</span>
      <span className="text-xs tabular-nums text-muted-foreground">{shown}</span>
    </div>
  );
}

interface ToneKnobsProps {
  tone: Tone;
  defaultTone: Tone;
  onChange: (tone: Tone) => void;
  status: string;
  busy?: boolean;
}

/** The four knobs in front of the hidden voice chain. */
export function ToneKnobs({ tone, defaultTone, onChange, status, busy }: ToneKnobsProps) {
  const { t } = useTranslation();
  const isDefault = KNOBS.every(({ key }) => tone[key] === defaultTone[key]);

  return (
    <section className="rounded-lg border bg-card p-4" aria-labelledby="tone-heading">
      <div className="mb-3 flex items-baseline justify-between gap-4">
        <div>
          <h2 id="tone-heading" className="text-sm font-semibold">
            {t('narration.tone.title')}
          </h2>
          <p className={cn('text-xs text-muted-foreground', busy && 'animate-pulse')}>{status}</p>
        </div>
        <Button
          size="sm"
          variant="ghost"
          disabled={isDefault}
          onClick={() => onChange(defaultTone)}
        >
          <RotateCcw className="mr-2 h-3.5 w-3.5" />
          {t('narration.tone.reset')}
        </Button>
      </div>
      <div className="grid grid-cols-4 gap-2">
        {KNOBS.map(({ key, min }) => (
          <Knob
            key={key}
            label={t(`narration.tone.${key}.label`)}
            low={t(`narration.tone.${key}.low`)}
            high={t(`narration.tone.${key}.high`)}
            value={tone[key]}
            min={min}
            defaultValue={defaultTone[key]}
            onChange={(value) => onChange({ ...tone, [key]: value })}
          />
        ))}
      </div>
    </section>
  );
}
