// SPDX-License-Identifier: MIT
import { ProjectStatus } from './nodu-embedded-protocol';

/** Each workbench operation is dispatched by an explicit backend allowlist. */
export type WorkbenchCall = <T = unknown>(action: string, args?: Record<string, unknown>) => Promise<T>;

export interface WorkbenchPaneProps {
    project: ProjectStatus;
    call: WorkbenchCall;
    refresh: () => Promise<void>;
    reveal: (file: string, line?: number) => Promise<void>;
    explain: (text: string) => Promise<void>;
    openProject?: (path: string) => Promise<void>;
}

/** Internal backend capabilities. This object is never exposed over RPC. */
export interface WorkbenchHost {
    project: ProjectStatus;
    resources: string;
    toolkit: string;
    builtinToolkit?: string;
    dataDir: string;
    request: (method: string, args: Record<string, unknown>, signal?: AbortSignal) => Promise<unknown>;
    emit: (event: string, data: unknown) => void;
    signal?: AbortSignal;
}
