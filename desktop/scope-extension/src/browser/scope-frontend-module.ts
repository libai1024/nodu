// SPDX-License-Identifier: MIT
import { ContainerModule } from '@theia/core/shared/inversify';
import { CommandContribution, MenuContribution } from '@theia/core/lib/common';
import { FrontendApplicationContribution, KeybindingContribution, WidgetFactory } from '@theia/core/lib/browser';
import { bindViewContribution } from '@theia/core/lib/browser/shell/view-contribution';
import { TabBarToolbarContribution } from '@theia/core/lib/browser/shell/tab-bar-toolbar';
import { ColorContribution } from '@theia/core/lib/browser/color-application-contribution';
import { ScopeSession } from './scope-session';
import { ScopeVisionWidget, ScopeDeviceWidget, ScopeVisionToolbarContribution } from './scope-widgets';
import { ScopeColorContribution, ScopeThemeContribution } from './scope-theme';
import { ScopeDeviceContribution, ScopeLayoutState, ScopeToolbar, ScopeVisionContribution, ScopeWorkbenchContribution } from './scope-workbench';
import { NoduVisionToolsContribution } from './nodu-vision-tools';
import { NoduFileToolsContribution } from './nodu-file-tools';
import { NoduMediaToolsContribution } from './nodu-media-tools';
import { NoduTerminalContribution } from './nodu-terminal-tools';
import { NoduFileDocsContribution } from './nodu-file-docs';
import { NoduEditorMenusContribution } from './nodu-editor-menus';
import { NoduDeviceModel } from './nodu-device-client';
import { NoduResources } from './nodu-resources-client';
import { NODU_UPDATE_SCHEMA, NoduUpdateContribution } from './nodu-update';
import { PreferenceContribution } from '@theia/core/lib/common/preferences/preference-schema';
import { NoduConsoleWidget } from './nodu-console-widget';
import { NoduBoardGuideContribution, NoduBoardWidget } from './nodu-board-widget';
import { NoduWorkbenchContribution, NoduWorkbenchWidget } from './nodu-workbench-widget';
import '../../style/workbench.css';
import { ScopeConsoleContribution } from './scope-workbench';
import { NoduBoardFilesContribution, NoduBoardFilesWidget } from './nodu-board-files';
import { NoduTutorModel } from './nodu-tutor-model';
import { NoduTutorContextTransfer } from './nodu-tutor-context-transfer';
import { NoduTutorHintsContribution } from './nodu-tutor-hints';
import { NoduTutorToolbarContribution, NoduTutorViewContribution, NoduTutorWidget } from './nodu-tutor-widget';
import { NoduAiSettingsContribution, NoduAiSettingsPopover, NoduSidebarBottomMenuWidget } from './nodu-ai-settings';
import { NoduProfessionalSettings } from './nodu-professional-settings';
import { SidebarBottomMenuWidget } from '@theia/core/lib/browser/shell/sidebar-bottom-menu-widget';
import '../../style/scope.css';
import '../../style/widgets.css';
import '../../style/layout.css';
import '../../style/device.css';
import '../../style/board-guide.css';
import '../../style/tutor.css';
import '../../style/tutor-task.css';
import '../../style/embedded.css';
import '../../style/select.css';
import { NoduEmbeddedModel } from './nodu-embedded-model';
import { NoduArduinoContribution } from './nodu-arduino-contribution';
import { NoduArduinoModel } from './nodu-arduino-model';
import { NoduArduinoLibrariesWidget, NoduArduinoLibrariesContribution } from './nodu-arduino-libraries';
import { NoduEmbeddedPanel } from './nodu-embedded-panel';
import { NoduSourceDebug } from './nodu-source-debug';
import { NoduEmbeddedContribution } from './nodu-embedded-contribution';
import { NoduFieldContribution } from './nodu-field-contribution';
import '../../style/field-feedback.css';
import { NoduStartPage, NoduStartContribution } from './nodu-start-page';
import { NoduBottomPanelWidget, NoduBottomPanelContribution } from './nodu-bottom-panel';
import { NoduShellPanelWidget } from './nodu-shell-panel';
import { NoduProblemsPanel } from './nodu-problems-panel';
import { TerminalCreationHandler } from '@theia/terminal/lib/browser/terminal-creation-handler';
import { NoduClangdClient } from './nodu-clangd-client';
import { NoduArduinoLanguageClient } from './nodu-arduino-language-client';
import { NoduDiagnostics } from './nodu-diagnostics';
import { MonacoEditorProvider } from '@theia/monaco/lib/browser/monaco-editor-provider';
import { NoduMonacoEditorProvider } from './nodu-monaco-editor-provider';

export default new ContainerModule((bind, _unbind, _isBound, rebind) => {
    rebind(MonacoEditorProvider).to(NoduMonacoEditorProvider).inSingletonScope();
    bind(NoduDiagnostics).toSelf().inSingletonScope();
    bind(CommandContribution).toService(NoduDiagnostics);
    bind(NoduDeviceModel).toSelf().inSingletonScope();
    // STM32 C workbench (0.2.1): inert until a folder with nodu.json kind stm32-hal is open.
    bind(NoduEmbeddedModel).toSelf().inSingletonScope();
    bind(NoduArduinoModel).toSelf().inSingletonScope();
    bind(NoduArduinoContribution).toSelf().inSingletonScope();
    bind(CommandContribution).toService(NoduArduinoContribution);
    bind(KeybindingContribution).toService(NoduArduinoContribution);
    bind(NoduArduinoLibrariesWidget).toSelf();
    bind(WidgetFactory).toDynamicValue(ctx => ({ id: NoduArduinoLibrariesWidget.ID, createWidget: () => ctx.container.get(NoduArduinoLibrariesWidget) })).inSingletonScope();
    bindViewContribution(bind, NoduArduinoLibrariesContribution);
    bind(FrontendApplicationContribution).toService(NoduArduinoLibrariesContribution);
    bind(NoduEmbeddedPanel).toSelf();
    bind(NoduShellPanelWidget).toSelf().inSingletonScope();
    bind(NoduProblemsPanel).toSelf().inSingletonScope();
    bind(NoduBottomPanelWidget).toSelf().inSingletonScope();
    bind(WidgetFactory).toDynamicValue(ctx => ({ id: NoduBottomPanelWidget.ID, createWidget: () => ctx.container.get(NoduBottomPanelWidget) })).inSingletonScope();
    bind(NoduBottomPanelContribution).toSelf().inSingletonScope();
    for (const contribution of [FrontendApplicationContribution, CommandContribution, MenuContribution, TerminalCreationHandler]) {
        bind(contribution).toService(NoduBottomPanelContribution);
    }
    bind(NoduSourceDebug).toSelf().inSingletonScope();
    for (const contribution of [FrontendApplicationContribution, CommandContribution, KeybindingContribution]) {
        bind(contribution).toService(NoduSourceDebug);
    }
    bind(NoduEmbeddedContribution).toSelf().inSingletonScope();
    for (const contribution of [FrontendApplicationContribution, CommandContribution, MenuContribution, KeybindingContribution]) {
        bind(contribution).toService(NoduEmbeddedContribution);
    }
    bind(NoduFieldContribution).toSelf().inSingletonScope();
    for (const contribution of [FrontendApplicationContribution, CommandContribution, MenuContribution]) {
        bind(contribution).toService(NoduFieldContribution);
    }
    bind(NoduStartPage).toSelf();
    bind(WidgetFactory).toDynamicValue(ctx => ({ id: NoduStartPage.ID, createWidget: () => ctx.container.get(NoduStartPage) })).inSingletonScope();
    bindViewContribution(bind, NoduStartContribution);
    bind(FrontendApplicationContribution).toService(NoduStartContribution);
    bind(NoduClangdClient).toSelf().inSingletonScope();
    bind(FrontendApplicationContribution).toService(NoduClangdClient);
    bind(CommandContribution).toService(NoduClangdClient);
    bind(NoduArduinoLanguageClient).toSelf().inSingletonScope();
    bind(FrontendApplicationContribution).toService(NoduArduinoLanguageClient);
    bind(CommandContribution).toService(NoduArduinoLanguageClient);
    bind(ScopeSession).toSelf().inSingletonScope();
    bind(ScopeLayoutState).toSelf().inSingletonScope();
    bind(ScopeToolbar).toSelf().inSingletonScope();
    bind(ScopeVisionWidget).toSelf();
    bind(ScopeDeviceWidget).toSelf();
    bind(NoduConsoleWidget).toSelf();
    bind(NoduBoardWidget).toSelf();
    bind(NoduWorkbenchWidget).toSelf();
    bind(WidgetFactory).toDynamicValue(ctx => ({ id: NoduWorkbenchWidget.ID, createWidget: () => ctx.container.get(NoduWorkbenchWidget) })).inSingletonScope();
    bindViewContribution(bind, NoduWorkbenchContribution);
    bind(WidgetFactory).toDynamicValue(ctx => ({ id: NoduBoardWidget.ID, createWidget: () => ctx.container.get(NoduBoardWidget) })).inSingletonScope();
    bindViewContribution(bind, NoduBoardGuideContribution);
    bind(WidgetFactory).toDynamicValue(ctx => ({ id: ScopeVisionWidget.ID, createWidget: () => ctx.container.get(ScopeVisionWidget) })).inSingletonScope();
    bind(WidgetFactory).toDynamicValue(ctx => ({ id: ScopeDeviceWidget.ID, createWidget: () => ctx.container.get(ScopeDeviceWidget) })).inSingletonScope();
    bindViewContribution(bind, ScopeVisionContribution);
    bind(ScopeVisionToolbarContribution).toSelf().inSingletonScope();
    bind(CommandContribution).toService(ScopeVisionToolbarContribution);
    bind(TabBarToolbarContribution).toService(ScopeVisionToolbarContribution);
    bindViewContribution(bind, ScopeDeviceContribution);
    bindViewContribution(bind, ScopeConsoleContribution);
    bind(NoduBoardFilesWidget).toSelf();
    bind(WidgetFactory).toDynamicValue(ctx => ({ id: NoduBoardFilesWidget.ID, createWidget: () => ctx.container.get(NoduBoardFilesWidget) })).inSingletonScope();
    bindViewContribution(bind, NoduBoardFilesContribution);
    bind(ScopeThemeContribution).toSelf().inSingletonScope();
    bind(FrontendApplicationContribution).toService(ScopeThemeContribution);
    bind(ScopeColorContribution).toSelf().inSingletonScope();
    bind(ColorContribution).toService(ScopeColorContribution);
    bind(ScopeWorkbenchContribution).toSelf().inSingletonScope();
    for (const contribution of [FrontendApplicationContribution, CommandContribution, MenuContribution, KeybindingContribution]) {
        bind(contribution).toService(ScopeWorkbenchContribution);
    }
    bind(NoduVisionToolsContribution).toSelf().inSingletonScope();
    bind(CommandContribution).toService(NoduVisionToolsContribution);
    bind(MenuContribution).toService(NoduVisionToolsContribution);
    bind(NoduFileToolsContribution).toSelf().inSingletonScope();
    bind(CommandContribution).toService(NoduFileToolsContribution);
    bind(MenuContribution).toService(NoduFileToolsContribution);
    bind(NoduMediaToolsContribution).toSelf().inSingletonScope();
    bind(CommandContribution).toService(NoduMediaToolsContribution);
    bind(MenuContribution).toService(NoduMediaToolsContribution);
    bind(NoduFileDocsContribution).toSelf().inSingletonScope();
    for (const contribution of [FrontendApplicationContribution, CommandContribution, MenuContribution]) {
        bind(contribution).toService(NoduFileDocsContribution);
    }
    bind(NoduEditorMenusContribution).toSelf().inSingletonScope();
    for (const contribution of [FrontendApplicationContribution, CommandContribution, MenuContribution, KeybindingContribution]) {
        bind(contribution).toService(NoduEditorMenusContribution);
    }
    bind(NoduTerminalContribution).toSelf().inSingletonScope();
    for (const contribution of [FrontendApplicationContribution, CommandContribution, MenuContribution, KeybindingContribution]) {
        bind(contribution).toService(NoduTerminalContribution);
    }
    bind(NoduResources).toSelf().inSingletonScope();
    bind(NoduUpdateContribution).toSelf().inSingletonScope();
    bind(FrontendApplicationContribution).toService(NoduUpdateContribution);
    bind(PreferenceContribution).toConstantValue({ schema: NODU_UPDATE_SCHEMA });
    // Teaching steps (T1): bound last so its first-open runs after the workbench applied its layout.
    bind(NoduTutorModel).toSelf().inSingletonScope();
    bind(NoduTutorContextTransfer).toSelf().inSingletonScope();
    bind(FrontendApplicationContribution).toService(NoduTutorContextTransfer);
    bind(CommandContribution).toService(NoduTutorContextTransfer);
    bind(NoduTutorWidget).toSelf();
    bind(WidgetFactory).toDynamicValue(ctx => ({ id: NoduTutorWidget.ID, createWidget: () => ctx.container.get(NoduTutorWidget) })).inSingletonScope();
    bindViewContribution(bind, NoduTutorViewContribution);
    bind(NoduTutorToolbarContribution).toSelf().inSingletonScope();
    bind(TabBarToolbarContribution).toService(NoduTutorToolbarContribution);
    // The corner gear and AI settings commands share one professional settings window.
    bind(NoduProfessionalSettings).toSelf().inSingletonScope();
    bind(NoduAiSettingsPopover).toSelf().inSingletonScope();
    bind(NoduAiSettingsContribution).toSelf().inSingletonScope();
    bind(FrontendApplicationContribution).toService(NoduAiSettingsContribution);
    bind(CommandContribution).toService(NoduAiSettingsContribution);
    bind(NoduSidebarBottomMenuWidget).toSelf();
    rebind(SidebarBottomMenuWidget).toService(NoduSidebarBottomMenuWidget);
    bind(NoduTutorHintsContribution).toSelf().inSingletonScope();
    for (const contribution of [FrontendApplicationContribution, CommandContribution, KeybindingContribution, MenuContribution]) {
        bind(contribution).toService(NoduTutorHintsContribution);
    }
});
