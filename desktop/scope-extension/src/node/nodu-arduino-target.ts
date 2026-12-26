// SPDX-License-Identifier: MIT
import { ArduinoOfflineBundle, ArduinoOfflineManifest, ArduinoStaging, readBundledProfile } from './nodu-arduino-offline';

const toolchains = {
    esp32c3: ['esp-rv32', 'esp32c3-libs'],
    esp32s3: ['esp-x32', 'esp32s3-libs'],
} as const;
const shared = ['esptool_py', 'mkspiffs', 'mklittlefs'];
const builtins = ['ctags', 'dfu-discovery', 'mdns-discovery', 'serial-discovery', 'serial-monitor'];
export type ArduinoTarget = keyof typeof toolchains;
export const isArduinoTarget = (chip: unknown): chip is ArduinoTarget => chip === 'esp32c3' || chip === 'esp32s3';

interface Tool { name: string; version: string; packager: string }
interface Platform { version: string; toolsDependencies: Tool[] }
interface System { archiveFileName: string; checksum: string; size: string | number }
interface Package { name: string; platforms: Platform[]; tools: (Tool & { systems: System[] })[] }
export interface ArduinoTargetPlan extends ArduinoStaging { targets: ArduinoTarget[] }

// CLI 1.5.1 merges tools by packager/name/version and keeps the *first*
// archive for each host. Pruned compilers need a distinct profile version
// so the CLI cannot select the original archives in its default index.
export const slimCompilerVersion = '2601.0.0-nodu.1';
export function arduinoProfileToolVersion(manifest: ArduinoOfflineManifest, name: string, version: string): string {
    const id = 'esp32:' + name + '@' + version;
    const slim = manifest.slimmedPackages?.[id];
    if (!slim) { return version; }
    const archive = manifest.components?.find(item => item.id === id)?.archive;
    const file = manifest.files.find(item => item.kind === 'package' && item.path === archive);
    if (!['win32-x64', 'darwin-arm64'].includes(manifest.host) || version !== '2601' || !['esp-rv32', 'esp-x32'].includes(name)
        || !file || slim.slimmedSha256 !== file.sha256 || slim.slimmedSize !== file.size) {
        throw new Error('Arduino 裁剪工具与离线清单不匹配，请修复 Nodu 安装（' + id + '）。');
    }
    return slimCompilerVersion;
}

/** CLI 1.5.1 installs *every* tool declared in the platform's installed.json.
 * Project only the dependencies of verified targets plus the one being installed.
 * All URLs, versions and digests still come from the bundled, verified profile. */
export async function planArduinoTarget(bundle: ArduinoOfflineBundle, chip: ArduinoTarget,
    ready: readonly ArduinoTarget[]): Promise<ArduinoTargetPlan> {
    const { manifest } = bundle;
    const invalid = (name: string): never => { throw new Error(`Arduino 离线组件不完整，请修复 Nodu 安装（${name}）。`); };
    const record = manifest.files.find(f => f.kind === 'profile' && f.target?.endsWith('/installed.json')) ?? invalid('installed.json');
    const bytes = await readBundledProfile(bundle, record);
    const profile = JSON.parse(bytes.toString('utf8')) as { packages: Package[] };
    const pack = profile.packages.find(p => p.name === 'esp32') ?? invalid('esp32');
    const platform = pack.platforms.find(p => p.version === manifest.coreVersion) ?? invalid('Core');
    const targets = [...new Set([...ready, chip])].sort();
    const names = new Set([...shared, ...targets.flatMap(t => toolchains[t])]);
    const missing = new Set<string>(ready.includes(chip) ? [] : toolchains[chip]);
    const archives = new Set<string>();
    const archive = (id: string, kind: 'package' | 'cli') => {
        const components = manifest.components?.filter(c => c.id === id);
        if (components?.length !== 1) { return invalid(id); }
        return manifest.files.find(file => file.kind === kind && file.path === components[0].archive) ?? invalid(id);
    };
    if (!ready.length) {
        archives.add(archive('arduino-cli@' + manifest.cliVersion, 'cli').path);
        for (const name of builtins) {
            const component = manifest.components?.find(c => c.id.startsWith('builtin:' + name + '@')) ?? invalid(name);
            archives.add(archive(component.id, 'package').path);
        }
    }
    const dependencies = platform.toolsDependencies.filter(dep => dep.packager === 'esp32' && names.has(dep.name));
    for (const name of names) {
        const matching = dependencies.filter(d => d.name === name);
        if (matching.length !== 1) { invalid(name); }
        const { version } = matching[0];
        const file = archive('esp32:' + name + '@' + version, 'package');
        const tool = pack.tools.find(t => t.name === name && t.version === version);
        if (!tool?.systems.some(s => file.target === 'downloads/packages/' + s.archiveFileName
            && Number(s.size) === file.size && s.checksum.toLowerCase() === 'sha-256:' + file.sha256)) { invalid(name); }
        const local = arduinoProfileToolVersion(manifest, name, version);
        if (local !== version) {
            if (!tool || pack.tools.some(t => t.name === name && t.version === local)) { return invalid(name); }
            tool.version = matching[0].version = local;
        }
        if (!ready.length || missing.has(name)) { archives.add(file.path); }
    }
    platform.toolsDependencies = dependencies;
    return { archives, targets, profile: { record, bytes: Buffer.from(JSON.stringify(profile)) } };
}
