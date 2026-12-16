import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { AlertTriangle, Loader2, PenLine, Sparkles, Wand2, X } from 'lucide-react';
import { useEffect, useMemo, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Button } from '@/components/ui/button';
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from '@/components/ui/select';
import { Slider } from '@/components/ui/slider';
import { Textarea } from '@/components/ui/textarea';
import { useToast } from '@/components/ui/use-toast';
import { apiClient } from '@/lib/api/client';
import {
  CUES,
  type Cue,
  type CueName,
  EMOTIONS,
  type Emotion,
  type Performance,
  type PerformanceEdit,
  type PerformanceStyle,
  type Tone,
} from '@/lib/api/types';
import { BOTTOM_SAFE_AREA_PADDING } from '@/lib/constants/ui';
import { useEngineCapabilities } from '@/lib/hooks/useEngineCapabilities';
import { useProfiles } from '@/lib/hooks/useProfiles';
import { cn } from '@/lib/utils/cn';
import { useGenerationStore } from '@/stores/generationStore';
import { usePlayerStore } from '@/stores/playerStore';
import { ToneKnobs } from './ToneKnobs';

const DRAFT_KEY = 'cueframe.narration.draft';
const PROFILE_DEFAULT = '__profile_default__';

const EMOTION_TINT: Record<Emotion, string> = {
  neutral: '',
  happy: 'bg-amber-400/20 decoration-amber-400',
  sad: 'bg-sky-400/20 decoration-sky-400',
  angry: 'bg-red-500/20 decoration-red-500',
  excited: 'bg-orange-400/20 decoration-orange-400',
  calm: 'bg-teal-400/20 decoration-teal-400',
  surprised: 'bg-violet-400/20 decoration-violet-400',
  sarcastic: 'bg-lime-400/20 decoration-lime-400',
  whisper: 'bg-slate-400/25 decoration-slate-400',
};

interface Selection {
  start: number;
  end: number;
}

interface Draft {
  performance: Performance | null;
  profileId: string;
  engine: string;
  /** Unset until a knob moves: the voice default applies. */
  tone?: Tone;
  /** The narration this page generated last; the knobs re-tone it. */
  lastGenerationId?: string;
}

function loadDraft(): Draft {
  try {
    const saved = JSON.parse(localStorage.getItem(DRAFT_KEY) ?? 'null');
    if (saved && typeof saved === 'object')
      return { performance: null, profileId: '', engine: '', ...saved };
  } catch {
    // A damaged draft starts fresh.
  }
  return { performance: null, profileId: '', engine: '' };
}

function plainText(performance: Performance | null): string {
  return (performance?.parts ?? []).map((p) => (p.kind === 'text' ? p.text : '')).join('');
}

function hasMarks(performance: Performance | null): boolean {
  return (performance?.parts ?? []).some(
    (p) =>
      p.kind === 'cue' ||
      (p.style && (p.style.emotion !== 'neutral' || p.style.pitch_semitones !== 0)),
  );
}

const WORD_CHAR = /[\p{L}\p{N}'’-]/u;

/**
 * Widens a selection to whole words, so a loose drag never splits one. A
 * caret (empty selection) moves to the nearest word edge, where a cue fits.
 */
function snapToWords(chars: string[], start: number, end: number): Selection {
  const inWord = (i: number) => i >= 0 && i < chars.length && WORD_CHAR.test(chars[i]);
  if (start === end) {
    let left = start;
    let right = start;
    while (inWord(left - 1) && inWord(left)) left--;
    while (inWord(right) && inWord(right - 1)) right++;
    let at = start - left <= right - start ? left : right;
    // A cue after a word goes after its punctuation too: "bug, [laugh]".
    if (at === right) while (at < chars.length && /[^\s\p{L}\p{N}]/u.test(chars[at])) at++;
    return { start: at, end: at };
  }
  while (inWord(start - 1) && inWord(start)) start--;
  while (inWord(end) && inWord(end - 1)) end++;
  return { start, end };
}

/**
 * Offset of a DOM point in the script's plain text, counted in Unicode
 * characters like the core's edits (the DOM counts UTF-16 units).
 */
function offsetOf(node: Node | null, offset: number): number | null {
  const element = node?.nodeType === Node.TEXT_NODE ? node.parentElement : (node as Element | null);
  const span = element?.closest<HTMLElement>('[data-start]');
  if (!span) return null;
  const start = Number(span.dataset.start);
  const words = span.firstChild;
  if (node === words) return start + [...(words?.textContent ?? '').slice(0, offset)].length;
  // The span itself before its words, or the pitch marker after them.
  return node === span && offset === 0 ? start : start + [...(words?.textContent ?? '')].length;
}

export function NarrationTab() {
  const { t } = useTranslation();
  const { toast } = useToast();
  const queryClient = useQueryClient();
  const { data: profiles } = useProfiles();
  const engines = useEngineCapabilities();
  const addPendingGeneration = useGenerationStore((s) => s.addPendingGeneration);
  const isPlayerVisible = usePlayerStore((s) => !!s.audioUrl);
  const setAudioWithAutoPlay = usePlayerStore((s) => s.setAudioWithAutoPlay);

  const [draft, setDraft] = useState<Draft>(loadDraft);
  const lastIsGenerating = useGenerationStore(
    (s) => !!draft.lastGenerationId && s.pendingGenerationIds.has(draft.lastGenerationId),
  );
  const [mode, setMode] = useState<'write' | 'direct'>(draft.performance ? 'direct' : 'write');
  const [text, setText] = useState(() => plainText(draft.performance));
  const [selection, setSelection] = useState<Selection | null>(null);
  const [style, setStyle] = useState<PerformanceStyle>({ emotion: 'neutral', pitch_semitones: 0 });
  const [pauseMs, setPauseMs] = useState(600);
  const passageRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    localStorage.setItem(DRAFT_KEY, JSON.stringify(draft));
  }, [draft]);

  const profile = profiles?.find((p) => p.id === draft.profileId) ?? profiles?.[0];
  const voiceEngines = useMemo(
    () =>
      [...engines.values()].filter(
        (e) =>
          profile && !e.unavailable_reason && e.voice_types.includes(profile.voice_type as never),
      ),
    [engines, profile],
  );
  const voice = profile
    ? { profile_id: profile.id, engine: draft.engine || undefined, language: profile.language }
    : null;

  const edit = useMutation({
    mutationFn: (change: PerformanceEdit) => apiClient.editPerformance(draft.performance, change),
    onSuccess: ({ performance }) => {
      setDraft((d) => ({ ...d, performance }));
      setSelection(null);
      window.getSelection()?.removeAllRanges();
    },
    onError: (error) =>
      toast({
        title: t('narration.editFailed'),
        description: (error as Error).message,
        variant: 'destructive',
      }),
  });

  const compiled = useQuery({
    queryKey: ['narrationCompile', voice, draft.performance],
    queryFn: () => apiClient.compileNarration(voice!, draft.performance!),
    enabled: !!voice && !!draft.performance && mode === 'direct',
    retry: false,
  });

  const defaultTone = useQuery({
    queryKey: ['narrationDefaultTone'],
    queryFn: () => apiClient.getDefaultTone(),
    staleTime: Number.POSITIVE_INFINITY,
    select: (data) => data.tone,
  });
  const tone = draft.tone ?? defaultTone.data ?? null;
  const retoneTimer = useRef<number | undefined>(undefined);
  /** A knob moved while the last take was still generating with the earlier tone. */
  const retoneLater = useRef(false);

  const retone = useMutation({
    mutationFn: ({ id, tone }: { id: string; tone: Tone }) => apiClient.setNarrationTone(id, tone),
    onSuccess: (version) => {
      queryClient.invalidateQueries({ queryKey: ['history'] });
      setAudioWithAutoPlay(
        apiClient.getVersionAudioUrl(version.id),
        version.generation_id,
        profile?.id ?? null,
        t('narration.title'),
      );
    },
  });

  function changeTone(next: Tone) {
    setDraft((d) => ({ ...d, tone: next }));
    window.clearTimeout(retoneTimer.current);
    const id = draft.lastGenerationId;
    if (!id) return;
    if (lastIsGenerating) {
      retoneLater.current = true;
      return;
    }
    retoneTimer.current = window.setTimeout(() => retone.mutate({ id, tone: next }), 400);
  }

  useEffect(() => () => window.clearTimeout(retoneTimer.current), []);

  // Once the last take finishes, catch it up with knobs moved while it was generating.
  // biome-ignore lint/correctness/useExhaustiveDependencies: runs only when generation finishes.
  useEffect(() => {
    if (lastIsGenerating || !retoneLater.current || !draft.lastGenerationId || !draft.tone) return;
    retoneLater.current = false;
    retone.mutate({ id: draft.lastGenerationId, tone: draft.tone });
  }, [lastIsGenerating]);

  let toneStatus = t('narration.tone.next');
  if (retone.isPending) toneStatus = t('narration.tone.applying');
  else if (lastIsGenerating) toneStatus = t('narration.tone.waiting');
  else if (retone.isError) toneStatus = (retone.error as Error).message;
  else if (draft.lastGenerationId) toneStatus = t('narration.tone.live');

  const generate = useMutation({
    mutationFn: () => apiClient.generateNarration(voice!, draft.performance!, tone),
    onSuccess: (generation) => {
      addPendingGeneration(generation.id);
      retoneLater.current = false;
      setDraft((d) => ({ ...d, lastGenerationId: generation.id }));
      queryClient.invalidateQueries({ queryKey: ['history'] });
      toast({
        title: t('narration.generating'),
        description: t('narration.generatingDescription'),
      });
    },
    onError: (error) =>
      toast({
        title: t('narration.generateFailed'),
        description: (error as Error).message,
        variant: 'destructive',
      }),
  });

  function finishWriting() {
    if (text.trim() && text !== plainText(draft.performance)) {
      edit.mutate({ from_text: text }, { onSuccess: () => setMode('direct') });
    } else if (draft.performance) {
      setMode('direct');
    }
  }

  function readSelection() {
    const sel = window.getSelection();
    if (!sel || !passageRef.current?.contains(sel.anchorNode)) return;
    const a = offsetOf(sel.anchorNode, sel.anchorOffset);
    const b = offsetOf(sel.focusNode, sel.focusOffset);
    if (a === null || b === null) return;
    setSelection(snapToWords([...plainText(draft.performance)], Math.min(a, b), Math.max(a, b)));
  }

  function insertCue(cue: CueName) {
    if (!selection) return;
    const value: Cue = cue === 'pause' ? { cue, ms: pauseMs } : { cue };
    edit.mutate({ insert_cue: { at: selection.end, cue: value } });
  }

  const hasSelection = !!selection && selection.end > selection.start;
  const busy = edit.isPending;
  let offset = 0;

  return (
    <div className={cn('h-full overflow-y-auto', isPlayerVisible && BOTTOM_SAFE_AREA_PADDING)}>
      <div className="mx-auto max-w-4xl space-y-6 px-8 pb-10 pt-16">
        <header className="flex flex-wrap items-end justify-between gap-4">
          <div>
            <h1 className="text-2xl font-semibold">{t('narration.title')}</h1>
            <p className="text-sm text-muted-foreground">{t('narration.subtitle')}</p>
          </div>
          <div className="flex items-center gap-2">
            <Select
              value={profile?.id ?? ''}
              onValueChange={(profileId) => setDraft((d) => ({ ...d, profileId, engine: '' }))}
            >
              <SelectTrigger className="w-48">
                <SelectValue placeholder={t('narration.chooseVoice')} />
              </SelectTrigger>
              <SelectContent>
                {profiles?.map((p) => (
                  <SelectItem key={p.id} value={p.id}>
                    {p.name}
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>
            <Select
              value={draft.engine || PROFILE_DEFAULT}
              onValueChange={(engine) =>
                setDraft((d) => ({ ...d, engine: engine === PROFILE_DEFAULT ? '' : engine }))
              }
              disabled={!profile}
            >
              <SelectTrigger className="w-48">
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                <SelectItem value={PROFILE_DEFAULT}>{t('narration.voiceDefaultEngine')}</SelectItem>
                {voiceEngines.map((e) => (
                  <SelectItem key={e.engine} value={e.engine}>
                    {e.display_name}
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>
            <Button
              onClick={() => generate.mutate()}
              disabled={!voice || !draft.performance || mode !== 'direct' || generate.isPending}
            >
              {generate.isPending ? (
                <Loader2 className="mr-2 h-4 w-4 animate-spin" />
              ) : (
                <Sparkles className="mr-2 h-4 w-4" />
              )}
              {t('narration.generate')}
            </Button>
          </div>
        </header>

        {mode === 'write' ? (
          <section className="space-y-3">
            <Textarea
              value={text}
              onChange={(e) => setText(e.target.value)}
              placeholder={t('narration.placeholder')}
              className="min-h-[220px] text-base leading-relaxed"
              autoFocus
            />
            <div className="flex items-center justify-between">
              <p className="text-xs text-muted-foreground">
                {hasMarks(draft.performance) && text !== plainText(draft.performance)
                  ? t('narration.rewriteClearsMarks')
                  : t('narration.writeHint')}
              </p>
              <Button onClick={finishWriting} disabled={!text.trim() || busy}>
                <Wand2 className="mr-2 h-4 w-4" />
                {t('narration.direct')}
              </Button>
            </div>
          </section>
        ) : (
          <section className="space-y-4">
            <div className="flex flex-wrap items-center gap-2 rounded-lg border bg-card p-3">
              <Select
                value={style.emotion}
                onValueChange={(emotion) =>
                  setStyle((s) => ({ ...s, emotion: emotion as Emotion }))
                }
              >
                <SelectTrigger className="w-36" aria-label={t('narration.emotion')}>
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  {EMOTIONS.map((e) => (
                    <SelectItem key={e} value={e}>
                      {t(`narration.emotions.${e}`)}
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
              <div className="flex w-44 items-center gap-2">
                <span className="text-xs text-muted-foreground">{t('narration.pitch')}</span>
                <Slider
                  min={-6}
                  max={6}
                  step={1}
                  value={[style.pitch_semitones]}
                  onValueChange={([v]) => setStyle((s) => ({ ...s, pitch_semitones: v }))}
                  aria-label={t('narration.pitch')}
                />
                <span className="w-6 text-right text-xs tabular-nums">
                  {style.pitch_semitones > 0 ? `+${style.pitch_semitones}` : style.pitch_semitones}
                </span>
              </div>
              <Button
                size="sm"
                variant="secondary"
                disabled={!hasSelection || busy}
                onClick={() => selection && edit.mutate({ style_range: { ...selection, style } })}
              >
                {t('narration.applyToSelection')}
              </Button>
              <div className="mx-1 h-6 w-px bg-border" />
              <Select
                onValueChange={(cue) => insertCue(cue as CueName)}
                value=""
                disabled={!selection || busy}
              >
                <SelectTrigger className="w-40" aria-label={t('narration.insertCue')}>
                  <SelectValue placeholder={t('narration.insertCue')} />
                </SelectTrigger>
                <SelectContent>
                  {CUES.map((c) => (
                    <SelectItem key={c} value={c}>
                      {c === 'pause'
                        ? t('narration.cues.pauseMs', { ms: pauseMs })
                        : t(`narration.cues.${c}`)}
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
              <Select value={String(pauseMs)} onValueChange={(v) => setPauseMs(Number(v))}>
                <SelectTrigger className="w-24" aria-label={t('narration.pauseLength')}>
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  {[300, 600, 1000, 2000].map((ms) => (
                    <SelectItem key={ms} value={String(ms)}>
                      {ms / 1000} s
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
              <Button
                size="sm"
                variant="ghost"
                className="ml-auto"
                onClick={() => setMode('write')}
              >
                <PenLine className="mr-2 h-4 w-4" />
                {t('narration.editWords')}
              </Button>
            </div>

            <div
              ref={passageRef}
              role="document"
              onMouseUp={readSelection}
              onKeyUp={readSelection}
              className="min-h-[220px] cursor-text whitespace-pre-wrap rounded-lg border bg-background p-5 text-lg leading-loose"
              aria-label={t('narration.passage')}
            >
              {draft.performance?.parts.map((part, index) => {
                if (part.kind === 'cue') {
                  const label =
                    part.cue === 'pause'
                      ? t('narration.cues.pauseMs', { ms: part.ms })
                      : t(`narration.cues.${part.cue}`);
                  return (
                    <span
                      // biome-ignore lint/suspicious/noArrayIndexKey: parts have no ids; order is the identity.
                      key={index}
                      contentEditable={false}
                      className="mx-1 inline-flex select-none items-center gap-1 rounded-full border border-accent/50 bg-accent/15 px-2 align-middle text-xs text-accent"
                    >
                      {label}
                      <button
                        type="button"
                        aria-label={t('narration.removeCue', { cue: label })}
                        onClick={() => edit.mutate({ remove_cue: { index } })}
                        className="rounded-full hover:bg-accent/25"
                      >
                        <X className="h-3 w-3" />
                      </button>
                    </span>
                  );
                }
                const start = offset;
                offset += [...part.text].length;
                const emotion = part.style?.emotion ?? 'neutral';
                const pitch = part.style?.pitch_semitones ?? 0;
                return (
                  <span
                    // biome-ignore lint/suspicious/noArrayIndexKey: parts have no ids; order is the identity.
                    key={index}
                    data-start={start}
                    className={cn(
                      EMOTION_TINT[emotion],
                      emotion !== 'neutral' && 'rounded underline decoration-2 underline-offset-4',
                    )}
                    title={
                      emotion !== 'neutral' || pitch
                        ? `${t(`narration.emotions.${emotion}`)}${pitch ? ` · ${pitch > 0 ? '+' : ''}${pitch}` : ''}`
                        : undefined
                    }
                  >
                    {part.text}
                    {pitch !== 0 && (
                      <sup
                        className="ml-0.5 select-none text-[10px] text-muted-foreground"
                        contentEditable={false}
                      >
                        {pitch > 0 ? `↑${pitch}` : `↓${-pitch}`}
                      </sup>
                    )}
                  </span>
                );
              })}
            </div>

            <p className="text-xs text-muted-foreground">
              {hasSelection ? t('narration.selectionHint') : t('narration.directHint')}
            </p>

            {compiled.data && compiled.data.unsupported.length > 0 && (
              <div className="flex items-start gap-2 rounded-lg border border-amber-500/40 bg-amber-500/10 p-3 text-sm">
                <AlertTriangle className="mt-0.5 h-4 w-4 shrink-0 text-amber-500" />
                <span>
                  {t('narration.unsupported', {
                    engine: engines.get(compiled.data.engine)?.display_name ?? compiled.data.engine,
                    marks: compiled.data.unsupported.join(', '),
                  })}
                </span>
              </div>
            )}
            {compiled.error && (
              <p className="text-sm text-destructive">{(compiled.error as Error).message}</p>
            )}
            {compiled.data && (
              <p className="text-xs text-muted-foreground">
                {t('narration.takes', {
                  count: compiled.data.takes.filter((take) => take.kind === 'speak').length,
                  engine: engines.get(compiled.data.engine)?.display_name ?? compiled.data.engine,
                })}
              </p>
            )}
          </section>
        )}

        {tone && defaultTone.data && (
          <ToneKnobs
            tone={tone}
            defaultTone={defaultTone.data}
            onChange={changeTone}
            status={toneStatus}
            busy={retone.isPending}
          />
        )}
      </div>
    </div>
  );
}
