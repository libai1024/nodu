// SPDX-License-Identifier: MIT
import { CommandSpec } from '../command';
import { buildCommands } from './build';
import { deviceCommands } from './device';
import { mcpCommand } from './mcp';
import { monitorCommand } from './monitor';
import { observeCommands } from './observe';
import { projectCommands } from './project';
import { projectToolCommands, sizeCommand } from './project-tools';
import { updateCommand } from './update';

/** Command table; help order follows this list. */
export const COMMANDS: CommandSpec[] = [
    ...projectCommands, ...buildCommands, sizeCommand, ...deviceCommands, monitorCommand, ...observeCommands, ...projectToolCommands, updateCommand, mcpCommand,
];

export function findCommand(name: string): CommandSpec | undefined {
    return COMMANDS.find(command => command.name === name);
}
