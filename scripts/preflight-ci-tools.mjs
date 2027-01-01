import { spawnSync } from "node:child_process";
import path from "node:path";
import process from "node:process";
import { pathToFileURL } from "node:url";

export const requiredTools = [
  { name: "ffmpeg", args: ["-version"] },
  { name: "ffprobe", args: ["-version"] },
  { name: "python3", args: ["--version"] },
  { name: "bash", args: ["--version"] },
  { name: "jq", args: ["--version"] },
];

export const linuxNativeLibraries = [
  { name: "webkit2gtk-4.1", package: "libwebkit2gtk-4.1-dev", args: ["--modversion", "webkit2gtk-4.1"] },
  { name: "gtk+-3.0", package: "libgtk-3-dev", args: ["--modversion", "gtk+-3.0"] },
];

const toolHints = {
  linux: {
    ffmpeg: "sudo apt-get install -y ffmpeg",
    ffprobe: "sudo apt-get install -y ffmpeg",
    python3: "sudo apt-get install -y python3",
    bash: "sudo apt-get install -y bash",
    jq: "sudo apt-get install -y jq",
  },
  macos: {
    ffmpeg: "brew install ffmpeg",
    ffprobe: "brew install ffmpeg",
    python3: "brew install python3",
    bash: "bash ships with macOS; install Xcode Command Line Tools if missing",
    jq: "brew install jq",
  },
  windows: {
    ffmpeg: "choco install ffmpeg -y",
    ffprobe: "choco install ffmpeg -y",
    python3: "ensure python3 resolves (setup-python or a python3.exe copy/shim)",
    bash: "add Git Bash to PATH (C:\\Program Files\\Git\\bin)",
    jq: "choco install jq -y",
  },
};

const platformHints = {
  linux: "Install missing prerequisites with apt before running tests.",
  macos: "Install missing prerequisites with Homebrew before running tests.",
  windows:
    "Use Chocolatey for ffmpeg/jq, put Git Bash and jq on PATH, and ensure python3 resolves before running tests.",
};

export function normalizePlatform(platform = process.platform) {
  if (platform === "darwin") return "macos";
  if (platform === "win32") return "windows";
  return platform;
}

function defaultRunCommand(command, args) {
  try {
    const result = spawnSync(command, args, {
      encoding: "utf8",
      env: process.env,
    });
    return {
      status: result.status,
      signal: result.signal,
      stdout: result.stdout ?? "",
      stderr: result.stderr ?? "",
      error: result.error,
    };
  } catch (error) {
    return {
      status: null,
      signal: null,
      stdout: "",
      stderr: "",
      error: error instanceof Error ? error : new Error(String(error)),
    };
  }
}

function commandFailure(result) {
  if (result?.error) {
    return result.error instanceof Error ? result.error.message : String(result.error);
  }
  if (result?.signal) {
    return `terminated by signal ${result.signal}`;
  }
  if (typeof result?.status !== "number") {
    return "did not return an exit status";
  }
  if (result.status !== 0) {
    return `exited with status ${result.status}`;
  }
  return null;
}

function firstVersionLine(result) {
  const text = `${result?.stdout ?? ""}\n${result?.stderr ?? ""}`;
  return (
    text
      .split(/\r?\n/)
      .map((line) => line.trim())
      .find((line) => line.length > 0) ?? ""
  );
}

function checkCommand(command, args, runCommand) {
  const result = runCommand(command, args);
  const failure = commandFailure(result);
  if (failure) {
    return { ok: false, detail: failure };
  }
  const version = firstVersionLine(result);
  if (!version) {
    return { ok: false, detail: "produced no version output" };
  }
  return { ok: true, version };
}

export function runPreflight(options = {}) {
  const platform = normalizePlatform(options.platform ?? process.platform);
  const runCommand = options.runCommand ?? defaultRunCommand;
  const write = options.write ?? ((line) => console.log(line));
  const writeError = options.writeError ?? ((line) => console.error(line));
  const failures = [];

  for (const tool of requiredTools) {
    const outcome = checkCommand(tool.name, tool.args, runCommand);
    if (outcome.ok) {
      write(`[preflight] ${tool.name}: ${outcome.version}`);
    } else {
      failures.push({
        label: tool.name,
        detail: outcome.detail,
        hint: toolHints[platform]?.[tool.name],
      });
    }
  }

  if (platform === "linux") {
    for (const library of linuxNativeLibraries) {
      const outcome = checkCommand("pkg-config", library.args, runCommand);
      if (outcome.ok) {
        write(`[preflight] ${library.name}: ${outcome.version}`);
      } else {
        failures.push({
          label: library.name,
          detail: outcome.detail,
          hint: `sudo apt-get install -y pkg-config ${library.package}`,
        });
      }
    }
  }

  if (failures.length > 0) {
    for (const failure of failures) {
      const hint = failure.hint ? ` — ${failure.hint}` : "";
      writeError(
        `[preflight] missing or failing prerequisite: ${failure.label} (${failure.detail})${hint}`,
      );
    }
    const platformHint = platformHints[platform];
    if (platformHint) {
      writeError(`[preflight] ${platformHint}`);
    }
    writeError(
      `[preflight] ${failures.length} prerequisite(s) failed on ${platform}; tests cannot run until these are installed.`,
    );
    return { exitCode: 1, failures, platform };
  }

  write(`[preflight] all required tools and native libraries are available on ${platform}`);
  return { exitCode: 0, failures: [], platform };
}

export function main(argv = process.argv.slice(2), deps = {}) {
  if (argv.includes("--help")) {
    const write = deps.write ?? ((line) => console.log(line));
    write("Usage: node scripts/preflight-ci-tools.mjs");
    return 0;
  }
  return runPreflight(deps).exitCode;
}

const invokedPath = process.argv[1];
const isMain =
  invokedPath !== undefined &&
  import.meta.url === pathToFileURL(path.resolve(invokedPath)).href;

if (isMain) {
  process.exitCode = main();
}
