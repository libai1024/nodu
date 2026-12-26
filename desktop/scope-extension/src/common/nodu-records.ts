// SPDX-License-Identifier: MIT
/** Stable facts shared by both toolchains. buildId identifies a run, bundle identifies its output. */
export interface BuildReceipt {
    schema: 1;
    buildId: string;
    project: string;
    target: string;
    configuration: string;
    toolchain: string;
    inputDigest: string;
    dependencyDigest?: string;
    binarySha256: string;
    elfSha256?: string;
    bundle: string;
    createdAt: string;
}

export interface DeviceOperation {
    operationId: string;
    buildId: string;
    writeOutcome: 'notStarted' | 'toolSucceeded' | 'failed' | 'unknown';
    verification: 'unconfirmed' | 'toolVerified' | 'readbackMatched';
    monitor: 'notRequested' | 'restored' | 'unavailable' | 'cancelled';
    port?: string;
    uploadPort?: string;
    createdAt: number;
    error?: string;
    output?: string;
}

export interface DebugSession {
    sessionId: string;
    receipt?: BuildReceipt;
    bundle: string;
    pauseId: number;
}

export interface SourceLocation { file: string; line: number; func?: string; address: string; role: string }
export interface CrashReport { receipt: BuildReceipt; locations: SourceLocation[]; sourceChanged: boolean }

export interface CpuRegister { name: string; value?: number; error?: string }
export interface DebugFrame { level?: string; addr?: string; func?: string; file?: string; fullname?: string; line?: string }
export interface SourceStop extends Partial<DebugSession> {
    state: 'closed' | 'starting' | 'running' | 'stopped' | 'error';
    path?: string;
    frame?: DebugFrame;
    identity?: unknown;
    reason?: string;
    error?: string;
    verified?: boolean;
}
export interface SourcePoint { id: string; line: number; condition?: string; hitCondition?: string; logMessage?: string }
export interface PointStatus { id: string; verified: boolean; actualLine?: number; number?: string; message?: string }
