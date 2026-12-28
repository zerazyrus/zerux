import type { EnvironmentId } from "@zerux/contracts/baseSchemas";
import {
  ZERUX_PROJECT_FILE_NAME,
  type ZeruxProjectFile,
  type ZeruxProjectFileScript,
} from "@zerux/contracts/zeruxProjectFile";
import { parseZeruxProjectFile } from "@zerux/shared/zeruxProjectFile";

import { useProjectFileQuery } from "~/components/files/projectFilesQueryState";

const NO_SCRIPTS: ReadonlyArray<ZeruxProjectFileScript> = [];

export interface ZeruxProjectFileState {
  status: "loading" | "missing" | "invalid" | "valid";
  file: ZeruxProjectFile | null;
  scripts: ReadonlyArray<ZeruxProjectFileScript>;
  refresh: () => void;
}

export function useZeruxProjectFileState(
  environmentId: EnvironmentId,
  cwd: string | null,
): ZeruxProjectFileState {
  const query = useProjectFileQuery(
    environmentId,
    cwd ?? "",
    ZERUX_PROJECT_FILE_NAME,
    cwd !== null,
  );
  const contents = query.data && !query.data.truncated ? query.data.contents : null;
  const isPending = query.isPending;
  const refresh = query.refresh;
  if (contents === null) {
    return {
      status: isPending ? "loading" : "missing",
      file: null,
      scripts: NO_SCRIPTS,
      refresh,
    } as const;
  }
  const file = parseZeruxProjectFile(contents);
  if (file === null) {
    return { status: "invalid", file: null, scripts: NO_SCRIPTS, refresh } as const;
  }
  return { status: "valid", file, scripts: file.scripts ?? NO_SCRIPTS, refresh } as const;
}
