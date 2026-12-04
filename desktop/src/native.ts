import type { Studio, StudioVersion } from "./studio";

export type Job = {
  id: string;
  status: string;
  error: string | null;
  createdAt: string;
  blockId?: string;
  voiceName?: string | null;
};

export type Version = Pick<StudioVersion, "id" | "text" | "createdAt"> & Partial<StudioVersion>;

export type Project = {
  name: string;
  path: string;
  text: string;
  referenceName: string | null;
  transcript: string;
  jobs: Job[];
  versions: Version[];
  studio?: Studio;
};

export type Settings = { baseUrl: string; hasToken: boolean };
