// SPDX-License-Identifier: MIT
import type { ArduinoMaintenance, ArduinoMaintenanceResult, ArduinoStorage } from './nodu-arduino-storage-protocol';
import { Diagnostic } from './nodu-embedded-protocol';
import { ArduinoLibraryQuery, ArduinoLibraryList, ArduinoLibraryChange, ArduinoLibraryChangeResult } from './nodu-arduino-libraries-protocol';

export const NODU_ARDUINO_PATH = '/services/nodu-arduino';
export const ARDUINO_COMMANDS = { build: 'nodu.arduino.build', upload: 'nodu.arduino.upload', prepare: 'nodu.arduino.prepare', stop: 'nodu.arduino.stop', libraries: 'nodu.arduino.libraries', exportSource: 'nodu.arduino.exportSource', exportSimulation: 'nodu.arduino.exportSimulation' };
export interface ArduinoMonitorConfig { baud: number; encoding: 'utf-8' | 'gbk'; port?: string }
export interface ArduinoProjectInfo {
    path: string; profile: string; fqbn: string; boardName: string; chip: string; coreVersion: string;
    monitor: ArduinoMonitorConfig; port?: string; identity?: ArduinoPort; ready: boolean; missingPack?: string;
}
export interface ArduinoBoard { fqbn: string; name: string; chip: string }
export interface ArduinoBoardOption { id: string; label: string; value: string; values: { value: string; label: string }[] }
export interface ArduinoConfigureRequest { path: string; identity?: ArduinoPort; fqbn?: string; options?: Record<string, string>; monitor?: Partial<ArduinoMonitorConfig>; port?: string }
export interface ArduinoPort { path: string; label?: string; serialNumber?: string; vid?: number; pid?: number }
export interface ArduinoBuildRequest { path: string; operationId: string; /** Require a pre-build simulation input snapshot. */ simulation?: boolean }
export interface ArduinoBuildResult {
    capacity?: import('./nodu-embedded-protocol').Capacity;
    receipt?: import('./nodu-records').BuildReceipt;
    ok: boolean; cancelled?: boolean; stale?: boolean; diagnostics: Diagnostic[];
    buildPath?: string; buildToken?: string; error?: string;
    simulationReady?: boolean; simulationError?: string;
}
export interface ArduinoSimulationExportRequest extends ArduinoBuildRequest { buildToken: string; destination: string }
export interface ArduinoSimulationExportResult {
    ok: boolean; cancelled?: boolean; error?: string; path?: string; buildId?: string;
    packageSha256?: string; contentDigest?: string; elfSha256?: string; fullflashSha256?: string;
}
export interface ArduinoUploadRequest extends ArduinoBuildRequest { identity?: ArduinoPort; port: string; buildToken: string }
export interface ArduinoUploadResult { operation?: import("./nodu-records").DeviceOperation; ok: boolean; cancelled?: boolean; stale?: boolean; error?: string; monitorRestored?: boolean }
export type ArduinoPhase = 'preparing' | 'compiling' | 'uploading' | 'verifying' | 'restoring' | 'packaging';
export interface ArduinoEvent { operationId: string; path: string; line: string; phase?: ArduinoPhase }
export interface ArduinoClient { onArduinoOutput(event: ArduinoEvent): void }
export interface NoduArduinoService {
    storage(): Promise<ArduinoStorage>;
    maintain(request: ArduinoMaintenance): Promise<ArduinoMaintenanceResult>;
    inspect(path: string): Promise<ArduinoProjectInfo>;
    boards(path: string): Promise<ArduinoBoard[]>;
    boardOptions(path: string, fqbn?: string): Promise<ArduinoBoardOption[]>;
    configure(request: ArduinoConfigureRequest): Promise<ArduinoProjectInfo>;
    ports(): Promise<ArduinoPort[]>;
    prepare(request: ArduinoBuildRequest): Promise<ArduinoBuildResult>;
    compile(request: ArduinoBuildRequest): Promise<ArduinoBuildResult>;
    lastUpload(path: string): Promise<import('./nodu-records').DeviceOperation | undefined>;
    decodeCrash(path: string, log: string): Promise<import('./nodu-records').CrashReport>;
    upload(request: ArduinoUploadRequest): Promise<ArduinoUploadResult>;
    exportSource(request: ArduinoSimulationExportRequest): Promise<string>;
    exportSimulation(request: ArduinoSimulationExportRequest): Promise<ArduinoSimulationExportResult>;
    listLibraries(request: ArduinoLibraryQuery): Promise<ArduinoLibraryList>;
    changeLibrary(request: ArduinoLibraryChange): Promise<ArduinoLibraryChangeResult>;
    cancel(operationId: string): Promise<void>;
}
