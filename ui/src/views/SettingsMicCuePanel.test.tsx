import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { type DictPrefs, useDictPrefs } from "@/store/useDictPrefs";
import { useUiStore } from "@/store/useUiStore";

vi.mock("@/lib/platform", async (importOriginal) => ({
  ...await importOriginal<typeof import("@/lib/platform")>(),
  isMacOS: true,
}));
vi.mock("@/features/audio/MicControls", () => ({
  MicInputLevelRow: () => <div>实时音量</div>,
}));
vi.mock("@/views/dictation/DictationSections", () => ({
  MicRow: () => <div>输入设备</div>,
}));
vi.mock("@/views/models/ModelsPage", () => ({
  ModelsPage: () => <div>模型页</div>,
}));
vi.mock("@/views/SettingsSetupPanel", () => ({
  EnvironmentStatus: () => <div>环境状态</div>,
  setupStatusQuery: { key: "setup-status", fetch: vi.fn(async () => ({ checks: [] })) },
}));
vi.mock("@/views/SettingsStartupPanel", () => ({
  DataRootSection: () => <div>数据目录</div>,
  useStartupSettings: () => ({ startup: {}, startupMsg: "", saveStartup: vi.fn() }),
}));
vi.mock("@/views/SettingsUpdateSection", () => ({
  SettingsUpdateSection: () => <div>软件更新</div>,
}));
vi.mock("@/views/McpIntegrationSection", () => ({
  McpIntegrationSection: () => <div>MCP</div>,
}));

import { SettingsMicCuePanel } from "@/views/SettingsMicCuePanel";
import { SimpleSettings } from "@/views/simple/SimpleSettings";

describe("SettingsMicCuePanel & SimpleSettings microphone controls", () => {
  const patchMock = vi.fn(async (patch: Partial<DictPrefs>) => {
    useDictPrefs.setState(({ prefs }) => ({ prefs: { ...prefs, ...patch } }));
  });

  beforeEach(() => {
    patchMock.mockClear();
    useDictPrefs.setState((state) => ({
      ...state,
      prefs: {
        ...state.prefs,
        dictationMedia: "mute",
        cueEnabled: false,
        micAlwaysOn: false,
        keepAliveMs: 600000,
      },
      patch: patchMock,
    }));
    useUiStore.setState({ simpleSettingsSection: "audio" });
  });

  afterEach(cleanup);

  it("exposes microphone keep-alive directly in SimpleSettings audio section even when cues are off", () => {
    render(<SimpleSettings />);

    const select = screen.getByRole("combobox", { name: "麦克风保活" });
    expect(select).toHaveTextContent("10 分钟");

    fireEvent.click(select);
    fireEvent.click(screen.getByRole("option", { name: "用完即关" }));
    expect(patchMock).toHaveBeenCalledWith({ micAlwaysOn: false, keepAliveMs: 0 });
  });

  it("简单和专业模式共用语音输入的媒体设置", () => {
    const simple = render(<SimpleSettings />);
    const label = "语音输入时的媒体处理";
    fireEvent.click(screen.getByRole("combobox", { name: label }));
    fireEvent.click(screen.getByRole("option", { name: "降至原音量的 10%" }));
    expect(patchMock).toHaveBeenCalledWith({ dictationMedia: "duck" });
    simple.unmount();

    render(<SettingsMicCuePanel />);
    expect(screen.getByRole("combobox", { name: label })).toHaveTextContent("降至原音量的 10%");
  });

  it("hides the microphone group inside cue modal when showMicControls is false", () => {
    render(<SettingsMicCuePanel showMicControls={false} />);

    expect(screen.queryByRole("combobox", { name: "麦克风保活" })).not.toBeInTheDocument();
    expect(screen.getByText("启用音频提示")).toBeInTheDocument();
  });
});
