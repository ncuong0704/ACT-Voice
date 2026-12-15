export type Voice = {
  id: string;
  name: string;
  referenceId: string;
  referenceName: string;
  transcript: string;
};

export type Block = {
  id: string;
  text: string;
  voiceId: string | null;
  activeVersionId: string | null;
  pauseMs: number;
};

export type StudioVersion = {
  id: string;
  blockId: string;
  voiceId: string | null;
  voiceName: string | null;
  referenceId: string;
  transcript: string;
  text: string;
  durationMs: number;
  createdAt: string;
  fileName?: string;
};

export type AudioEdit = { startMs: number; endMs: number | null; speed: number; semitones: number };

export type Studio = { revision: number; voices: Voice[]; defaultVoiceId: string | null; blocks: Block[]; timeline?: unknown;
  audioEdits?: Record<string, AudioEdit> };

export function speaker(studio: Studio, block: Block) {
  return studio.voices.find(({ id }) => id === (block.voiceId ?? studio.defaultVoiceId));
}

export function isCurrent(studio: Studio, block: Block, version: StudioVersion) {
  const voice = speaker(studio, block);
  return version.blockId === block.id && version.text === block.text && version.voiceId === voice?.id &&
    version.referenceId === voice.referenceId && version.transcript === voice.transcript;
}

export function currentVersion(studio: Studio, block: Block, versions: StudioVersion[]) {
  return versions.find((version) => version.blockId === block.id && (
    block.activeVersionId ? version.id === block.activeVersionId : version.durationMs > 0 && isCurrent(studio, block, version)
  ));
}

export function pinChangedRecordings(before: Studio, after: Studio, versions: StudioVersion[]): Studio {
  const previousBlocks = new Map(before.blocks.map((block) => [block.id, block]));
  const blocks = after.blocks.map((block) => {
    const previous = previousBlocks.get(block.id);
    if (!previous || block.activeVersionId || previous.activeVersionId) return block;
    const recording = currentVersion(before, previous, versions);
    return recording && !isCurrent(after, block, recording) ? { ...block, activeVersionId: recording.id } : block;
  });
  return { ...after, blocks };
}

export function newBlock(text = "", voiceId: string | null = null): Block {
  return { id: crypto.randomUUID(), text, voiceId, activeVersionId: null, pauseMs: 0 };
}
