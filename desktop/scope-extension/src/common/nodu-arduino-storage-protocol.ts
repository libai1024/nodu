// SPDX-License-Identifier: MIT
export type ArduinoStorageChip = 'esp32c3' | 'esp32s3';
export interface ArduinoStorage {
    /** Logical sizes. Categories are disjoint. No paths are accepted back from the client. */
    bytes: number;
    shared: number;
    retained: number;
    /** Subset of retained under builds/ and projects/. Older servers report only retained. */
    historyBytes?: number;
    cache: { bytes: number; files: number; preview: string };
    chips: Record<ArduinoStorageChip, { bytes: number; state: 'absent' | 'unverified' | 'ready' }>;
    bundle: 'available' | 'missing' | 'external' | 'invalid' | 'import';
    pack?: { name: string; size: number; installedSize: number; canDownload: boolean; installed: boolean; bytes: number };
}

export type ArduinoMaintenance = { operationId: string } & (
    { kind: 'clean'; preview: string } | { kind: 'download' } | { kind: 'import'; file: string } | { kind: 'prepare' | 'repair'; chip: ArduinoStorageChip }
);
export interface ArduinoMaintenanceResult { removed: number; repaired: number }
