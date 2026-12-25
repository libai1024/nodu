// SPDX-License-Identifier: MIT
// Shared protocol between the Electron main updater host, the launcher/workbench
// UI surfaces, and the `nodu update` CLI helpers.

export const NODU_DEFAULT_UPDATE_FEED_URL = 'https://nodu.top/dl/nodu';
export const NODU_UPDATE_FEED_ENV = 'NODU_UPDATE_FEED_URL';
export const NODU_UPDATE_TRUST_KEY_ENV = 'NODU_UPDATE_TRUST_PUBLIC_KEY_HEX';

export const NODU_UPDATE_MAIN_PATH = '/services/nodu-update-main';
export const NoduUpdateMain = Symbol('NoduUpdateMain');

export type NoduApplyStrategy =
    | 'frontend_reload'
    | 'out_of_process_restart'
    | 'requires_full_installer';

export type NoduUpdatePhase =
    | 'idle'
    | 'checking'
    | 'up_to_date'
    | 'available'
    | 'staging'
    | 'ready'
    | 'applying'
    | 'readonly_install'
    | 'full_installer_required'
    | 'error';

export interface NoduUpdateSnapshot {
    readonly phase: NoduUpdatePhase;
    readonly currentVersion: string;
    readonly targetVersion?: string;
    readonly strategy?: NoduApplyStrategy;
    readonly estimatedDownloadBytes?: number;
    readonly downloadedBytes?: number;
    readonly planPath?: string;
    readonly notes?: string;
    readonly coordinatorBusy?: boolean;
    readonly blockers?: readonly string[];
    readonly errorCode?: string;
    readonly message?: string;
    readonly checkedAt?: number;
}

export interface NoduUpdateCheckRequest {
    readonly manual?: boolean;
}

/** Electron main-process RPC facade for background incremental updates. */
export interface NoduUpdateMain {
    getSnapshot(): Promise<NoduUpdateSnapshot>;
    checkAndStage(options?: NoduUpdateCheckRequest): Promise<NoduUpdateSnapshot>;
    applyStaged(): Promise<NoduUpdateSnapshot>;
}

/** Format byte sizes compactly for UI badges and CLI output (e.g. `2.3 KB`, `4.2 MB`). */
export function formatUpdateBytes(bytes: number | undefined): string {
    if (typeof bytes !== 'number' || !Number.isFinite(bytes) || bytes < 0) {
        return '';
    }
    if (bytes < 1024) {
        return `${Math.round(bytes)} B`;
    }
    if (bytes < 1024 * 1024) {
        return `${(bytes / 1024).toFixed(1)} KB`;
    }
    return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}
