import { useEffect, useRef, useState } from "react";

import { api, errorMessage, formatBytes } from "../api";
import { backendToolHint } from "../backendTools";
import {
  buildHfDownloadSpec,
  hfRoleLabel,
  selectedHfFiles,
  selectionForPaths,
  suggestedHfSelection,
  toggleHfFile,
} from "../hfRepoForm";
import { modelRuntimeLabel, modelSourceLabel } from "../modelRuntime";
import { canRunUpdate, shouldReopenRepoBrowser, updateBadge } from "../modelUpdates";
import type { Theme } from "../theme";
import type {
  BackendTools,
  CustomModelSpec,
  DownloadProgress,
  HfDownloadModelSpec,
  HfModelUpdateState,
  HfRepoInspection,
  ModelActionResult,
  ModelBackend,
  ModelInstallInfo,
  ModelMetadata,
  ModelSourceKind,
} from "../types";
import ContextHeader from "./ContextHeader";
import Icon from "./Icon";
import ModalDialog from "./ModalDialog";
import ThemeToggle from "./ThemeToggle";
import type { ToastData } from "./Toast";

interface Props {
  models: ModelMetadata[];
  loading: boolean;
  error: string | null;
  updates: Record<string, HfModelUpdateState>;
  progress: Record<string, DownloadProgress>;
  downloading: Record<string, boolean>;
  activeModelIds: string[];
  backendTools: BackendTools | null;
  updatingModelId: string | null;
  installInProgress: boolean;
  theme: Theme;
  onToggleTheme: () => void;
  onUpdatingChange: (modelId: string | null) => void;
  onDownload: (modelId: string) => void;
  onCancel: (modelId: string) => void;
  onRefresh: () => void;
  onRegisterCustom: (spec: CustomModelSpec) => Promise<boolean>;
  onRegisterHfDownload: (spec: HfDownloadModelSpec) => Promise<boolean>;
  onRemoveCustom: (modelId: string) => Promise<ModelActionResult>;
  onUninstall: (modelId: string) => Promise<ModelActionResult>;
  notify: (kind: ToastData["kind"], message: string, title?: string) => void;
}

const BACKEND_OPTIONS: { value: ModelBackend; label: string }[] = [
  { value: "onnx", label: "ONNX (sidecar ONNX runtime)" },
  { value: "gguf", label: "GGUF (whisper.cpp)" },
  { value: "qwen3_asr", label: "Qwen3-ASR GGUF (llama.cpp)" },
  { value: "seamless", label: "Seamless (Python sidecar)" },
  { value: "custom_sidecar", label: "Custom sidecar script" },
];

const HF_BACKEND_OPTIONS = BACKEND_OPTIONS.filter(
  (option) =>
    option.value === "gguf" || option.value === "onnx" || option.value === "qwen3_asr",
);

function backendLabel(backend: ModelBackend): string {
  switch (backend) {
    case "gguf":
      return "GGUF (whisper.cpp)";
    case "qwen3_asr":
      return "Qwen3-ASR GGUF (llama.cpp)";
    case "onnx":
      return "ONNX CTC";
    case "seamless":
      return "Seamless (Python sidecar)";
    case "custom_sidecar":
      return "Custom sidecar script";
    case "tiny_asr":
      return "TinyASR";
  }
}

function runtimeStatus(
  backend: ModelBackend,
  backendTools: BackendTools | null,
): { tone: "ok" | "warn" | "muted"; text: string } | null {
  if (backend === "gguf") {
    if (!backendTools) return null;
    return backendTools.whisper_cli
      ? { tone: "ok", text: "whisper-cli detected and ready" }
      : { tone: "warn", text: "whisper-cli not detected. Install it before running this model." };
  }
  if (backend === "qwen3_asr") {
    if (!backendTools) return null;
    return backendTools.llama_server
      ? { tone: "ok", text: "llama-server detected and ready" }
      : { tone: "warn", text: "llama-server not detected. Install it before running this model." };
  }
  if (backend === "onnx") {
    return {
      tone: "muted",
      text: "ONNX models run natively in-process with a vocabulary file, otherwise through the Python sidecar.",
    };
  }
  return {
    tone: "muted",
    text: "Python sidecar backends need Python 3 and their backend packages on PATH.",
  };
}

type DialogKind = "uninstall" | "remove";

interface DialogAction {
  kind: DialogKind;
  model: ModelMetadata;
}

function isCatalogFamily(model: ModelMetadata): boolean {
  return model.source_kind === "catalog" || model.source_kind === "hf_download";
}

export default function ModelsView({
  models,
  loading,
  error,
  updates,
  progress,
  downloading,
  activeModelIds,
  backendTools,
  updatingModelId,
  installInProgress,
  theme,
  onToggleTheme,
  onUpdatingChange,
  onDownload,
  onCancel,
  onRefresh,
  onRegisterCustom,
  onRegisterHfDownload,
  onRemoveCustom,
  onUninstall,
  notify,
}: Props) {
  const [formOpen, setFormOpen] = useState(false);
  const [name, setName] = useState("");
  const [sourceKind, setSourceKind] = useState<ModelSourceKind>("local_file");
  const [backend, setBackend] = useState<ModelBackend>("onnx");
  const [modelPath, setModelPath] = useState("");
  const [repoId, setRepoId] = useState("");
  const [inspection, setInspection] = useState<HfRepoInspection | null>(null);
  const [checkingRepo, setCheckingRepo] = useState(false);
  const [repoError, setRepoError] = useState<string | null>(null);
  const [selectedPaths, setSelectedPaths] = useState<string[]>([]);
  const [vocabPath, setVocabPath] = useState("");
  const [projectorPath, setProjectorPath] = useState("");
  const [extraArgs, setExtraArgs] = useState("");
  const [submitting, setSubmitting] = useState(false);
  const [repickModelId, setRepickModelId] = useState<string | null>(null);
  const inspectionSeqRef = useRef(0);
  const [openMenuId, setOpenMenuId] = useState<string | null>(null);

  const [dialogAction, setDialogAction] = useState<DialogAction | null>(null);
  const [installInfo, setInstallInfo] = useState<ModelInstallInfo | null>(null);
  const [infoError, setInfoError] = useState<string | null>(null);
  const [dialogError, setDialogError] = useState<string | null>(null);
  const [dialogBusy, setDialogBusy] = useState(false);

  useEffect(() => {
    if (!openMenuId) return;
    const onDown = (event: MouseEvent) => {
      if (!(event.target instanceof Element)) return;
      if (event.target.closest(".model-menu-wrap")) return;
      setOpenMenuId(null);
    };
    document.addEventListener("mousedown", onDown);
    return () => document.removeEventListener("mousedown", onDown);
  }, [openMenuId]);

  const chooseModelPath = async () => {
    try {
      const picked =
        sourceKind === "local_dir" ? await api.pickModelDirectory() : await api.pickModelFile();
      if (picked) setModelPath(picked);
    } catch (error) {
      notify("error", `Could not open picker: ${errorMessage(error)}`);
    }
  };

  const chooseVocabPath = async () => {
    try {
      const picked = await api.pickVocabFile();
      if (picked) setVocabPath(picked);
    } catch (error) {
      notify("error", `Could not open picker: ${errorMessage(error)}`);
    }
  };

  const chooseProjectorPath = async () => {
    try {
      const picked = await api.pickProjectorFile();
      if (picked) setProjectorPath(picked);
    } catch (error) {
      notify("error", `Could not open picker: ${errorMessage(error)}`);
    }
  };

  const resetForm = () => {
    inspectionSeqRef.current += 1;
    setCheckingRepo(false);
    setName("");
    setSourceKind("local_file");
    setBackend("onnx");
    setModelPath("");
    setRepoId("");
    setInspection(null);
    setRepoError(null);
    setSelectedPaths([]);
    setVocabPath("");
    setProjectorPath("");
    setExtraArgs("");
    setRepickModelId(null);
  };

  const selectSource = (kind: ModelSourceKind) => {
    inspectionSeqRef.current += 1;
    setCheckingRepo(false);
    setSourceKind(kind);
    setModelPath("");
    setProjectorPath("");
    setRepoId("");
    setInspection(null);
    setRepoError(null);
    setSelectedPaths([]);
    if (kind === "local_dir" && backend === "qwen3_asr") {
      setBackend("onnx");
    }
    if (
      kind === "hf_repo" &&
      backend !== "gguf" &&
      backend !== "onnx" &&
      backend !== "qwen3_asr"
    ) {
      setBackend("gguf");
    }
  };

  const selectBackend = (next: ModelBackend) => {
    setBackend(next);
    if (next !== "qwen3_asr") {
      setProjectorPath("");
      return;
    }
    if (sourceKind === "local_dir") {
      setSourceKind("local_file");
      setModelPath("");
      setProjectorPath("");
    }
  };

  const isHfSource = sourceKind === "hf_repo";
  const enabledVocabFiles =
    inspection?.files.filter((file) => file.enabled && file.role === "vocab") ?? [];
  const selectedVocabPath = inspection
    ? (selectedHfFiles(inspection, selectedPaths).find((file) => file.role === "vocab")?.path ?? "")
    : "";
  const hfBuild =
    isHfSource && inspection
      ? buildHfDownloadSpec({
          inspection,
          selection: selectedPaths,
          name,
          backend,
          extraArgs,
          language: "my",
        })
      : null;
  const hfValidationReason = hfBuild && !hfBuild.ok ? hfBuild.reason : null;

  const repickBlocked = Boolean(
    repickModelId && updatingModelId && updatingModelId !== repickModelId,
  );
  const canSubmit =
    !submitting &&
    !repickBlocked &&
    !installInProgress &&
    (isHfSource
      ? !checkingRepo && Boolean(inspection) && Boolean(hfBuild?.ok)
      : name.trim().length > 0 &&
        modelPath.trim().length > 0 &&
        (backend !== "qwen3_asr" ||
          (sourceKind === "local_file" && projectorPath.trim().length > 0)));

  const submitBlockedReason = isHfSource
    ? !inspection
      ? "Enter a repository ID and check it to see its files."
      : hfValidationReason ?? (name.trim().length === 0 ? "Enter a display name." : null)
    : name.trim().length === 0
      ? "Enter a display name."
      : modelPath.trim().length === 0
        ? sourceKind === "local_dir"
          ? "Choose a model folder."
          : "Choose a model file."
        : backend === "qwen3_asr" &&
            sourceKind === "local_file" &&
            projectorPath.trim().length === 0
          ? "Choose the projector GGUF required by Qwen3-ASR."
          : null;

  const checkRepository = async (
    id: string,
    options?: { name?: string; paths?: string[] },
  ) => {
    if (!id) return;
    const requestId = ++inspectionSeqRef.current;
    setCheckingRepo(true);
    setRepoError(null);
    setInspection(null);
    setSelectedPaths([]);
    try {
      const result = await api.inspectHfRepo(id);
      if (inspectionSeqRef.current !== requestId) return;
      setInspection(result);
      const kept = options?.paths?.length ? selectionForPaths(result, options.paths) : [];
      const hasKeptMain = kept.some((path) =>
        result.files.some(
          (file) => file.path === path && file.role === "main" && file.enabled,
        ),
      );
      setSelectedPaths(hasKeptMain ? kept : suggestedHfSelection(result));
      if (options?.name?.trim()) {
        setName(options.name.trim());
      } else if (result.suggestions.name) {
        setName(result.suggestions.name);
      }
      if (
        result.suggestions.backend === "gguf" ||
        result.suggestions.backend === "onnx" ||
        result.suggestions.backend === "qwen3_asr"
      ) {
        setBackend(result.suggestions.backend);
      } else {
        setBackend("gguf");
      }
    } catch (error) {
      if (inspectionSeqRef.current === requestId) {
        setRepoError(errorMessage(error));
      }
    } finally {
      if (inspectionSeqRef.current === requestId) {
        setCheckingRepo(false);
      }
    }
  };

  const handleCheckRepository = () => void checkRepository(repoId.trim());

  const openRepoBrowser = (repoIdValue: string, model: ModelMetadata) => {
    inspectionSeqRef.current += 1;
    setCheckingRepo(false);
    setFormOpen(true);
    setSourceKind("hf_repo");
    setModelPath("");
    setInspection(null);
    setRepoError(null);
    setSelectedPaths([]);
    setRepoId(repoIdValue);
    setRepickModelId(model.id);
    setExtraArgs(model.extra_args ?? "");
    if (backend !== "gguf" && backend !== "onnx" && backend !== "qwen3_asr") {
      setBackend("gguf");
    }
    void checkRepository(repoIdValue, {
      name: model.name,
      paths: model.hf_files.map((file) => file.path),
    });
  };

  const repickModel = repickModelId
    ? (models.find((model) => model.id === repickModelId) ?? null)
    : null;

  const handleUpdate = async (model: ModelMetadata) => {
    if (updatingModelId || installInProgress) return;
    onUpdatingChange(model.id);
    try {
      const outcome = await api.updateHfDownloadModel(model.id);
      if (shouldReopenRepoBrowser(outcome)) {
        notify(
          "info",
          `Files changed upstream (${outcome.missing_files.join(", ")}). Choose replacement files from the repository.`,
          "Re-pick repository files",
        );
        openRepoBrowser(outcome.repo_id || model.hf_repo || "", model);
      } else {
        notify(
          "success",
          `${model.name} updated to ${outcome.latest_sha.slice(0, 12)}.`,
          "Model updated",
        );
        onRefresh();
      }
    } catch (error) {
      const message = errorMessage(error);
      if (message.toLowerCase().includes("cancel")) {
        notify("info", "Model update was cancelled.", "Update cancelled");
      } else {
        notify("error", message, "Model update failed");
      }
    } finally {
      onUpdatingChange(null);
    }
  };

  const handleSubmit = async () => {
    if (!canSubmit) return;
    setSubmitting(true);
    try {
      if (isHfSource) {
        if (!hfBuild?.ok || !hfBuild.spec) return;
        if (repickModelId) {
          onUpdatingChange(repickModelId);
          try {
            const outcome = await api.repickHfDownloadModel(repickModelId, hfBuild.spec);
            if (shouldReopenRepoBrowser(outcome)) {
              notify(
                "info",
                `Files changed upstream (${outcome.missing_files.join(", ")}). Choose replacement files from the repository.`,
                "Re-pick repository files",
              );
              void checkRepository(outcome.repo_id || repoId.trim(), {
                name,
                paths: selectedPaths,
              });
              return;
            }
            notify(
              "success",
              `${hfBuild.spec.name} updated to ${outcome.latest_sha.slice(0, 12)}.`,
              "Model updated",
            );
            resetForm();
            setFormOpen(false);
            onRefresh();
          } catch (error) {
            const message = errorMessage(error);
            if (message.toLowerCase().includes("cancel")) {
              notify("info", "Model update was cancelled.", "Update cancelled");
            } else {
              notify("error", message, "Model update failed");
            }
          } finally {
            onUpdatingChange(null);
          }
          return;
        }
        const ok = await onRegisterHfDownload(hfBuild.spec);
        if (ok) {
          resetForm();
          setFormOpen(false);
        }
        return;
      }
      const spec: CustomModelSpec = {
        name: name.trim(),
        backend,
        source_kind: sourceKind,
        model_path: modelPath.trim(),
        vocab_path: vocabPath.trim() ? vocabPath.trim() : null,
        projector_path: projectorPath.trim() ? projectorPath.trim() : null,
        extra_args: extraArgs.trim() ? extraArgs.trim() : null,
        language: "my",
      };
      const ok = await onRegisterCustom(spec);
      if (ok) {
        resetForm();
        setFormOpen(false);
      }
    } finally {
      setSubmitting(false);
    }
  };

  const openDialog = async (kind: DialogKind, model: ModelMetadata) => {
    setOpenMenuId(null);
    setDialogAction({ kind, model });
    setInstallInfo(null);
    setInfoError(null);
    setDialogError(null);
    setDialogBusy(false);
    try {
      setInstallInfo(await api.getModelInstallInfo(model.id));
    } catch (error) {
      setInfoError(errorMessage(error));
    }
  };

  const closeDialog = () => {
    if (dialogBusy) return;
    setDialogAction(null);
    setInstallInfo(null);
    setInfoError(null);
    setDialogError(null);
  };

  const confirmDialog = async () => {
    if (!dialogAction) return;
    setDialogBusy(true);
    setDialogError(null);
    const outcome =
      dialogAction.kind === "uninstall"
        ? await onUninstall(dialogAction.model.id)
        : await onRemoveCustom(dialogAction.model.id);
    setDialogBusy(false);
    if (outcome.ok) {
      setDialogAction(null);
      setInstallInfo(null);
    } else {
      setDialogError(outcome.error ?? "Operation failed.");
    }
  };

  const dialogModel = dialogAction?.model ?? null;
  const installedModels = models.filter((model) => model.installed && isCatalogFamily(model));
  const availableModels = models.filter((model) => !model.installed && isCatalogFamily(model));
  const customModels = models.filter((model) => !isCatalogFamily(model));
  const status = runtimeStatus(backend, backendTools);

  const renderDetails = (model: ModelMetadata) => {
    const rows: [string, string][] = [];
    if (model.installed && model.model_path) rows.push(["Local path", model.model_path]);
    if (model.vocab_path) rows.push(["Vocabulary", model.vocab_path]);
    if (model.projector_path) rows.push(["Projector", model.projector_path]);
    if (model.extra_args) rows.push(["Extra arguments", model.extra_args]);
    if (model.hf_repo) {
      rows.push([
        "Hugging Face repository",
        model.hf_revision
          ? `${model.hf_repo} @ ${model.hf_revision.slice(0, 12)}`
          : model.hf_repo,
      ]);
    }
    if (model.hf_files.length > 0) rows.push(["Pinned files", `${model.hf_files.length}`]);
    if (model.version) rows.push(["Version", model.version]);
    if (model.license) rows.push(["License", model.license]);
    if (model.size_bytes) rows.push(["Size", formatBytes(model.size_bytes)]);
    rows.push(["Runtime", modelRuntimeLabel(model)]);
    return (
      <details className="model-details">
        <summary className="label-md muted">
          Technical details (paths, revision, vocabulary)
        </summary>
        <dl className="details-grid">
          {rows.map(([term, value]) => (
            <div key={term} className="details-pair">
              <dt className="body-sm muted">{term}</dt>
              <dd className="mono-sm mono-muted-strong break-all">{value}</dd>
            </div>
          ))}
        </dl>
      </details>
    );
  };

  const renderProgress = (model: ModelMetadata, dl: DownloadProgress | undefined) => {
    if (!dl) return null;
    const percent =
      dl.total_bytes && dl.total_bytes > 0
        ? Math.min(100, Math.round((dl.downloaded_bytes / dl.total_bytes) * 100))
        : null;
    const detail =
      dl.total_bytes && dl.total_bytes > 0
        ? `${formatBytes(dl.downloaded_bytes)} of ${formatBytes(dl.total_bytes)} (${percent ?? 0}%)`
        : `${formatBytes(dl.downloaded_bytes)} downloaded`;
    return (
      <>
        <div
          className="download-track"
          role="progressbar"
          aria-label={`${model.name} download progress`}
          aria-valuemin={0}
          aria-valuemax={100}
          aria-valuenow={percent ?? undefined}
        >
          <div
            className={`download-fill${percent === null ? " is-indeterminate" : ""}`}
            style={percent !== null ? { width: `${percent}%` } : undefined}
          />
        </div>
        <span className="mono-sm mono-muted tabular">{detail}</span>
      </>
    );
  };

  const renderModelMeta = (model: ModelMetadata) => {
    const isCustom = !isCatalogFamily(model);
    const license = model.license && model.license !== "unknown" ? model.license : null;
    const parts = [
      model.size_bytes ? formatBytes(model.size_bytes) : null,
      isCustom
        ? modelSourceLabel(model.source_kind)
        : license
          ? `${license}${license.includes("NC") ? " · Non-commercial" : ""}`
          : null,
      modelRuntimeLabel(model),
    ].filter((part): part is string => part !== null);
    return parts.join(" · ");
  };

  const renderBadges = (
    model: ModelMetadata,
    badge: { visible: boolean; label: string },
    toolHint: string | null,
  ) => {
    const isDownloading = Boolean(downloading[model.id]);
    return (
      <>
        {model.installed ? (
          <span className="badge badge-success">
            <span className="label-sm">Installed</span>
          </span>
        ) : isDownloading ? (
          <span className="badge badge-accent">
            <span className="label-sm">Downloading</span>
          </span>
        ) : toolHint ? (
          <span className="badge badge-error">
            <span className="label-sm">Missing runtime</span>
          </span>
        ) : (
          <span className="badge badge-status">
            <span className="label-sm">Not installed</span>
          </span>
        )}
        {isCatalogFamily(model) && badge.visible && (
          <span className="badge badge-accent">
            <span className="label-sm">{badge.label}</span>
          </span>
        )}
      </>
    );
  };

  const renderMenu = (
    model: ModelMetadata,
    busyReason: string | null,
    options: { allowUninstall: boolean; allowRemove: boolean },
  ) => {
    if (openMenuId !== model.id) return null;
    const installed = model.installed;
    const canDownloadAgain = installed && !downloading[model.id];
    return (
      <div className="model-menu-row model-menu-wrap">
        <div role="menu" aria-label={`Model actions for ${model.name}`} className="model-menu">
          {canDownloadAgain && (
            <>
              <button
                role="menuitem"
                type="button"
                className="menu-item"
                disabled={Boolean(busyReason)}
                onClick={() => {
                  setOpenMenuId(null);
                  onDownload(model.id);
                }}
              >
                <Icon name="refresh" size={16} className="muted-icon" />
                <span className="body-sm">Re-download model files</span>
              </button>
              {(options.allowUninstall || options.allowRemove) && (
                <div className="menu-divider" role="separator" />
              )}
            </>
          )}
          {options.allowUninstall && installed && (
            <button
              role="menuitem"
              type="button"
              className="menu-item menu-item-danger"
              disabled={Boolean(busyReason)}
              onClick={() => void openDialog("uninstall", model)}
            >
              <span className="label-md error-ink">Uninstall</span>
              <span className="body-sm muted">Delete model files but keep registration</span>
            </button>
          )}
          {options.allowRemove && (
            <button
              role="menuitem"
              type="button"
              className="menu-item menu-item-danger"
              disabled={Boolean(busyReason)}
              onClick={() => void openDialog("remove", model)}
            >
              <span className="label-md error-ink">Remove model</span>
              <span className="body-sm muted">Delete registration and owned files</span>
            </button>
          )}
        </div>
      </div>
    );
  };

  const renderModelCard = (model: ModelMetadata) => {
    const isCustom = !isCatalogFamily(model);
    const toolHint = backendToolHint(model, backendTools);
    const isHfDownload = model.source_kind === "hf_download";
    const isDownloading = Boolean(downloading[model.id]);
    const isUpdating = updatingModelId === model.id;
    const busyReason = installInProgress
      ? "An update installation is in progress"
      : isDownloading
        ? "A download is in progress"
        : isUpdating
          ? "An update is in progress"
          : activeModelIds.includes(model.id)
            ? "A transcription job is using this model"
            : null;
    const updateState = updates[model.id] ?? null;
    const badge = updateBadge(updateState);
    const updateDecision = canRunUpdate(updateState, busyReason, isUpdating);
    const dl = progress[model.id];
    const menuOpen = openMenuId === model.id;
    const canRedownload = !isCustom;
    const canUninstall = !isCustom && model.installed;
    const canRemove = isHfDownload;
    const hasMenu = canRedownload || canUninstall || canRemove;

    return (
      <div
        key={model.id}
        className={`model-card${isDownloading ? " is-downloading" : ""}`}
      >
        <div className="model-card-head">
          <div className="model-card-main">
            <div className="model-card-title-row">
              <span className="title-md">{model.name}</span>
              {renderBadges(model, badge, toolHint)}
            </div>
            <p className="body-sm muted">{model.description ?? model.id}</p>
            <p className="mono-sm mono-muted tabular">{renderModelMeta(model)}</p>
            {toolHint && <p className="body-sm error-text">{toolHint}</p>}
          </div>

          <div className="model-card-actions model-menu-wrap">
            {isCustom ? (
              <button
                type="button"
                className="btn btn-secondary btn-sm"
                onClick={() => void openDialog("remove", model)}
                disabled={Boolean(busyReason)}
              >
                <span>Remove</span>
              </button>
            ) : isDownloading ? (
              <button
                type="button"
                className="btn btn-secondary btn-sm"
                onClick={() => onCancel(model.id)}
              >
                <span>Cancel</span>
              </button>
            ) : isUpdating ? (
              <button
                type="button"
                className="btn btn-danger btn-sm"
                onClick={() => onCancel(model.id)}
              >
                <span>Cancel update</span>
              </button>
            ) : (
              <>
                {isHfDownload && badge.visible && (
                  <button
                    type="button"
                    className="btn btn-primary btn-sm"
                    onClick={() => void handleUpdate(model)}
                    disabled={!updateDecision.allowed}
                    title={updateDecision.reason ?? "Download the latest revision"}
                  >
                    <span>Update</span>
                  </button>
                )}
                {!model.installed && (
                  <button
                    type="button"
                    className="btn btn-secondary btn-sm"
                    onClick={() => onDownload(model.id)}
                    disabled={Boolean(busyReason)}
                  >
                    <Icon name="download" size={16} />
                    <span>Download</span>
                  </button>
                )}
                {hasMenu && (
                  <button
                    type="button"
                    className="icon-button"
                    aria-label={`More actions for ${model.name}`}
                    aria-expanded={menuOpen}
                    onClick={() => setOpenMenuId(menuOpen ? null : model.id)}
                  >
                    <Icon name="more_horiz" size={18} />
                  </button>
                )}
              </>
            )}
          </div>
        </div>

        {renderProgress(model, dl)}

        {busyReason && !isCustom && !isDownloading && !isUpdating && (
          <p className="body-sm muted">{busyReason}</p>
        )}

        {hasMenu && renderMenu(model, busyReason, { allowUninstall: canUninstall, allowRemove: canRemove })}

        {renderDetails(model)}
      </div>
    );
  };

  return (
    <>
      <ContextHeader
        title="Models"
        subtitle="Local speech recognition engines"
        theme={theme}
        onToggleTheme={onToggleTheme}
      >
        <button
          type="button"
          className="icon-button"
          onClick={onRefresh}
          disabled={loading}
          aria-label="Refresh models"
          title={loading ? "Refreshing models…" : "Refresh models"}
        >
          <Icon name="refresh" size={18} className={loading ? "spin" : undefined} />
        </button>
        <button
          type="button"
          className="btn btn-primary btn-sm"
          onClick={() => {
            if (formOpen) {
              resetForm();
              setFormOpen(false);
            } else {
              resetForm();
              setFormOpen(true);
            }
          }}
        >
          <Icon name="add" size={16} />
          <span>Add model</span>
        </button>
      </ContextHeader>

      <main className="page">
        {error && models.length === 0 ? (
          <div className="empty-card" role="alert">
            <span className="empty-card-icon">
              <Icon name="error" size={22} />
            </span>
            <h3 className="title-md">Could not load models</h3>
            <p className="body-sm muted">{error}</p>
            <button type="button" className="btn btn-secondary btn-sm" onClick={onRefresh} disabled={loading}>
              <Icon name="refresh" size={16} className={loading ? "spin" : undefined} />
              <span>{loading ? "Retrying…" : "Retry"}</span>
            </button>
          </div>
        ) : loading && models.length === 0 ? (
          <div className="empty-card" role="status">
            <span className="empty-card-icon">
              <Icon name="hourglass_top" size={22} />
            </span>
            <h3 className="title-md">Loading models…</h3>
            <p className="body-sm muted">Reading the local model catalog and installed weights.</p>
          </div>
        ) : (
          <>
            {error && (
              <div className="notice notice-error notice-row" role="alert">
                <div className="notice-main">
                  <Icon name="error" size={18} className="notice-icon" />
                  <div className="notice-copy">
                    <span className="notice-title">Could not refresh models</span>
                    <span className="notice-detail">{error}</span>
                  </div>
                </div>
              </div>
            )}

            <section aria-labelledby="installed-heading" className="section-stack">
              <h2 id="installed-heading" className="title-md headline-font">
                Installed
              </h2>
              <div className="card">
                {installedModels.length === 0 ? (
                  <div className="card-empty-row">
                    <p className="body-sm muted">
                      No models installed yet. Download one below to transcribe on this device.
                    </p>
                  </div>
                ) : (
                  <div className="list-divide">
                    {installedModels.map((model) => renderModelCard(model))}
                  </div>
                )}
              </div>
            </section>

            <section aria-labelledby="available-heading" className="section-stack">
              <h2 id="available-heading" className="title-md headline-font">
                Available to download
              </h2>
              <div className="card">
                {availableModels.length === 0 ? (
                  <div className="card-empty-row">
                    <p className="body-sm muted">Every catalog model is installed on this device.</p>
                  </div>
                ) : (
                  <div className="list-divide">
                    {availableModels.map((model) => renderModelCard(model))}
                  </div>
                )}
              </div>
            </section>

            <section aria-labelledby="custom-heading" className="section-stack">
              <h2 id="custom-heading" className="title-md headline-font">
                Custom models
              </h2>
              <div className="card">
                {customModels.length === 0 ? (
                  <div className="card-empty-row">
                    <p className="body-sm muted">
                      No custom models registered. Use <strong className="strong">Add model</strong> to
                      register a local file, folder, or Hugging Face repository.
                    </p>
                  </div>
                ) : (
                  <div className="list-divide">
                    {customModels.map((model) => renderModelCard(model))}
                  </div>
                )}
              </div>
            </section>
          </>
        )}
      </main>

      {formOpen && (
        <ModalDialog
          className="modal-wide"
          labelledBy="add-model-title"
          onEscape={() => {
            if (submitting) return;
            resetForm();
            setFormOpen(false);
          }}
          escapeEnabled={!submitting}
        >
          <header className="modal-head">
            <div className="modal-head-copy">
              <h2 id="add-model-title" className="modal-title">
                Add or register model
              </h2>
              <p className="modal-sub">
                Register a local model file, folder, or Hugging Face repository.
              </p>
            </div>
            <div className="row-tight">
              <ThemeToggle theme={theme} onToggle={onToggleTheme} compact />
              <button
                type="button"
                className="icon-button"
                aria-label="Close dialog"
                disabled={submitting}
                onClick={() => {
                  resetForm();
                  setFormOpen(false);
                }}
              >
                <Icon name="close" size={18} />
              </button>
            </div>
          </header>

          <div className="modal-body">
            <div className="stack-xs">
              <span className="label-md">Model source</span>
              <div role="tablist" aria-label="Model source" className="tab-group">
                <button
                  role="tab"
                  type="button"
                  aria-selected={sourceKind === "local_file"}
                  className={sourceKind === "local_file" ? "is-active" : ""}
                  onClick={() => selectSource("local_file")}
                >
                  <span className="label-md">Local file</span>
                </button>
                <button
                  role="tab"
                  type="button"
                  aria-selected={sourceKind === "local_dir"}
                  className={sourceKind === "local_dir" ? "is-active" : ""}
                  onClick={() => selectSource("local_dir")}
                >
                  <span className="label-md">Local folder</span>
                </button>
                <button
                  role="tab"
                  type="button"
                  aria-selected={sourceKind === "hf_repo"}
                  className={sourceKind === "hf_repo" ? "is-active" : ""}
                  onClick={() => selectSource("hf_repo")}
                >
                  <span className="label-md">Hugging Face</span>
                </button>
              </div>
            </div>

            {isHfSource ? (
              <>
                <div className="stack-xs">
                  <label className="label-md" htmlFor="hf-repo-input">
                    Repository ID
                  </label>
                  <div className="input-row">
                    <input
                      id="hf-repo-input"
                      type="text"
                      className="field-input mono-sm mono"
                      value={repoId}
                      placeholder="owner/repo"
                      onChange={(event) => {
                        inspectionSeqRef.current += 1;
                        setCheckingRepo(false);
                        setRepoId(event.target.value);
                        setInspection(null);
                        setRepoError(null);
                        setSelectedPaths([]);
                      }}
                    />
                    <button
                      type="button"
                      className="btn btn-secondary input-row-btn"
                      onClick={() => void handleCheckRepository()}
                      disabled={checkingRepo || repoId.trim().length === 0}
                    >
                      <span>{checkingRepo ? "Checking…" : "Check repository"}</span>
                    </button>
                  </div>
                  <p className="body-sm muted">
                    {repickModel
                      ? `Re-picking files for ${repickModel.name}. Check the repository to see which files changed, then replace the model's files.`
                      : "Adding pins the chosen files and marks the model Not installed. No download happens yet."}
                  </p>
                  {repoError && <p className="body-sm error-text">{repoError}</p>}
                </div>

                {inspection && (
                  <div className="hf-summary">
                    <div className="hf-summary-head">
                      <span className="row-tight">
                        <Icon name="check_circle" size={18} className="success-ink" />
                        <span className="title-sm">Repository verified</span>
                      </span>
                      <span className="mono-sm mono-muted">
                        rev {inspection.revision_sha.slice(0, 12)}
                      </span>
                    </div>
                    <div className="stack-xs">
                      <span className="label-sm muted">Selected files by role</span>
                      {inspection.files.map((file) => {
                        const checked = file.enabled && selectedPaths.includes(file.path);
                        return (
                          <label
                            key={file.path}
                            className={`hf-file-row${file.enabled ? "" : " is-disabled"}`}
                          >
                            <input
                              type="checkbox"
                              checked={checked}
                              disabled={!file.enabled}
                              onChange={() =>
                                setSelectedPaths((current) =>
                                  toggleHfFile(current, file, inspection.files),
                                )
                              }
                            />
                            <span className="hf-file-main">
                              <span className="label-md">{hfRoleLabel(file.role)}</span>
                              <span className="mono-sm mono-muted break-all">{file.path}</span>
                            </span>
                            <span className="mono-sm mono-muted hf-file-size">
                              {formatBytes(file.size_bytes)}
                            </span>
                            {!file.enabled && (
                              <span className="body-sm error-text hf-file-reason">
                                {file.disabled_reason ?? "Not supported by this version yet"}
                              </span>
                            )}
                          </label>
                        );
                      })}
                      {inspection.suggestions.backend ? (
                        <span className="body-sm muted">
                          Suggested backend: {backendLabel(inspection.suggestions.backend)}
                        </span>
                      ) : (
                        <span className="body-sm muted">
                          {inspection.suggestions.reason ?? "No usable files for this version yet."}
                        </span>
                      )}
                      {hfValidationReason && (
                        <p className="body-sm error-text">{hfValidationReason}</p>
                      )}
                    </div>
                  </div>
                )}
              </>
            ) : (
              <div className="stack-xs">
                <label className="label-md" htmlFor="model-source-path">
                  {sourceKind === "local_dir" ? "Model folder" : "Model file"}
                </label>
                <div className="input-row">
                  <input
                    id="model-source-path"
                    type="text"
                    className="field-input mono-sm mono"
                    value={modelPath}
                    placeholder={
                      sourceKind === "local_dir"
                        ? "/path/to/model-folder"
                        : backend === "qwen3_asr"
                          ? "/path/to/model.gguf"
                          : "/path/to/model.onnx"
                    }
                    onChange={(event) => setModelPath(event.target.value)}
                  />
                  <button
                    type="button"
                    className="btn btn-secondary input-row-btn"
                    onClick={() => void chooseModelPath()}
                  >
                    <span>Browse…</span>
                  </button>
                </div>
                <p className="body-sm muted">
                  Local files and folders must exist on this machine. Files are never modified or
                  deleted by registration.
                </p>
              </div>
            )}

            <div className="form-grid-2">
              <label className="stack-xs">
                <span className="label-md">Display name</span>
                <input
                  type="text"
                  className="field-input"
                  value={name}
                  placeholder="e.g. Burmese News Whisper v3"
                  onChange={(event) => setName(event.target.value)}
                />
              </label>
              <label className="stack-xs">
                <span className="label-md">Runtime backend</span>
                <span className="select-wrap">
                  <select
                    id="custom-model-backend"
                    className="field-input field-select"
                    value={backend}
                    onChange={(event) => selectBackend(event.target.value as ModelBackend)}
                  >
                    {(isHfSource ? HF_BACKEND_OPTIONS : BACKEND_OPTIONS).map((option) => (
                      <option key={option.value} value={option.value}>
                        {option.label}
                      </option>
                    ))}
                  </select>
                  <Icon name="expand_more" size={18} className="select-caret" />
                </span>
              </label>
            </div>

            {status && (
              <p
                className={`body-sm runtime-status runtime-status-${status.tone}`}
              >
                <Icon
                  name={status.tone === "ok" ? "check" : status.tone === "warn" ? "warning" : "info"}
                  size={15}
                />
                <span>{status.text}</span>
              </p>
            )}

            <details className="advanced-details">
              <summary className="label-md muted">
                Advanced settings (revision pin, custom flags)
              </summary>
              <div className="advanced-body">
                <p className="body-sm muted">
                  {isHfSource && inspection
                    ? `Revision pinned to ${inspection.revision_sha.slice(0, 12)}. ` +
                      "Default validation rules apply; re-check the repository if upstream files change."
                    : "Default validation rules apply. Pin a specific commit SHA if upstream files change."}
                </p>

                {backend === "qwen3_asr" && !isHfSource && (
                  <label className="stack-xs">
                    <span className="label-md">Projector file (mmproj GGUF)</span>
                    <div className="input-row">
                      <input
                        type="text"
                        className="field-input mono-sm mono"
                        value={projectorPath}
                        placeholder="/path/to/mmproj.gguf"
                        onChange={(event) => setProjectorPath(event.target.value)}
                      />
                      <button
                        type="button"
                        className="btn btn-secondary input-row-btn"
                        onClick={() => void chooseProjectorPath()}
                      >
                        <span>Browse…</span>
                      </button>
                    </div>
                    <span className="body-sm muted">
                      Required for Qwen3-ASR: llama.cpp loads the main GGUF with its multimodal
                      projector.
                    </span>
                  </label>
                )}

                <div className="form-grid-2">
                  {isHfSource ? (
                    <label className="stack-xs">
                      <span className="label-md">Vocabulary file (ONNX pair)</span>
                      <span className="select-wrap">
                        <select
                          id="hf-vocab-file"
                          className="field-input field-select"
                          value={selectedVocabPath}
                          disabled={!inspection || enabledVocabFiles.length === 0}
                          onChange={(event) => {
                            const path = event.target.value;
                            setSelectedPaths((current) => {
                              const vocabPaths = new Set(
                                (inspection?.files ?? [])
                                  .filter((file) => file.role === "vocab")
                                  .map((file) => file.path),
                              );
                              const withoutVocab = current.filter(
                                (selected) => !vocabPaths.has(selected),
                              );
                              return path ? [...withoutVocab, path] : withoutVocab;
                            });
                          }}
                        >
                          <option value="">
                            {enabledVocabFiles.length === 0 ? "No vocab.json available" : "None"}
                          </option>
                          {enabledVocabFiles.map((file) => (
                            <option key={file.path} value={file.path}>
                              {file.path}
                            </option>
                          ))}
                        </select>
                        <Icon name="expand_more" size={18} className="select-caret" />
                      </span>
                    </label>
                  ) : (
                    <label className="stack-xs">
                      <span className="label-md">Optional vocabulary / tokenizer file</span>
                      <div className="input-row">
                        <input
                          type="text"
                          className="field-input mono-sm mono"
                          value={vocabPath}
                          placeholder="vocab.json or tokenizer.json"
                          onChange={(event) => setVocabPath(event.target.value)}
                        />
                        <button
                          type="button"
                          className="btn btn-secondary input-row-btn"
                          onClick={() => void chooseVocabPath()}
                        >
                          <span>Pick…</span>
                        </button>
                      </div>
                    </label>
                  )}
                  <label className="stack-xs">
                    <span className="label-md">
                      {isHfSource ? "Optional extra arguments" : "Optional extra sidecar arguments"}
                    </span>
                    <input
                      type="text"
                      className="field-input mono-sm mono"
                      value={extraArgs}
                      placeholder="--beam 5 --hotwords 'my words'"
                      onChange={(event) => setExtraArgs(event.target.value)}
                    />
                  </label>
                </div>
              </div>
            </details>
          </div>

          <footer className="modal-foot">
            <span className="body-sm muted modal-foot-note">
              {submitting
                ? "Saving the model registration…"
                : repickModel
                  ? `Re-picking files for ${repickModel.name}.`
                  : (submitBlockedReason ?? (isHfSource
                      ? "All files verified for offline execution"
                      : "Local files are not modified or deleted"))}
            </span>
            <div className="row-tight">
              {submitting && isHfSource && repickModelId && updatingModelId === repickModelId && (
                <button type="button" className="btn btn-danger btn-sm" onClick={() => onCancel(repickModelId)}>
                  <span>Cancel update</span>
                </button>
              )}
              <button
                type="button"
                className="btn btn-tertiary"
                onClick={() => {
                  resetForm();
                  setFormOpen(false);
                }}
                disabled={submitting}
              >
                <span>Cancel</span>
              </button>
              <button
                type="button"
                className="btn btn-primary btn-sm"
                onClick={() => void handleSubmit()}
                disabled={!canSubmit}
              >
                <span>
                  {submitting
                    ? isHfSource
                      ? "Adding…"
                      : "Registering…"
                    : isHfSource
                      ? repickModelId
                        ? "Replace model files"
                        : "Register & download"
                      : "Register model"}
                </span>
              </button>
            </div>
          </footer>
        </ModalDialog>
      )}

      {dialogAction && dialogModel && (
        <ModalDialog
          className="modal-small"
          labelledBy="model-action-title"
          onEscape={closeDialog}
          escapeEnabled={!dialogBusy}
        >
          <header className="modal-head">
            <div className="modal-head-copy">
              <h2 id="model-action-title" className="modal-title">
                {dialogAction.kind === "uninstall" ? "Uninstall model?" : "Remove model?"}
              </h2>
              <p className="modal-sub">{dialogModel.name}</p>
            </div>
            <button
              type="button"
              className="icon-button"
              onClick={closeDialog}
              disabled={dialogBusy}
              aria-label="Close dialog"
            >
              <Icon name="close" size={18} />
            </button>
          </header>

          <div className="modal-body">
            {infoError ? (
              <p className="body-sm error-text">{infoError}</p>
            ) : !installInfo ? (
              <p className="body-sm muted">Checking installed files…</p>
            ) : (
              <>
                {dialogAction.kind === "uninstall" ? (
                  <>
                    <p className="body-md">
                      This deletes the downloaded files for this model. The registration stays and
                      the model can be downloaded again later. Transcripts and job history are
                      kept.
                    </p>
                    {installInfo.directory && (
                      <div className="path-box">
                        <span className="label-sm muted">Folder</span>
                        <span className="mono-sm mono-muted-strong break-all">
                          {installInfo.directory}
                        </span>
                      </div>
                    )}
                    <p className="body-md">
                      Disk space to free:{" "}
                      <strong className="mono strong">
                        {installInfo.disk_bytes > 0
                          ? formatBytes(installInfo.disk_bytes)
                          : "no files found on disk"}
                      </strong>
                    </p>
                    {!installInfo.installed && (
                      <p className="body-sm muted">
                        This model is already uninstalled; confirming only clears its install state.
                      </p>
                    )}
                  </>
                ) : dialogModel.source_kind === "hf_download" ? (
                  <>
                    <p className="body-md">
                      This removes the registration and deletes the model&apos;s app-owned downloaded
                      files. Local files elsewhere are not touched. Transcripts are kept, but job
                      history loses the link to this model.
                    </p>
                    {installInfo.directory && (
                      <div className="path-box">
                        <span className="label-sm muted">App-owned folder (deleted)</span>
                        <span className="mono-sm mono-muted-strong break-all">
                          {installInfo.directory}
                        </span>
                      </div>
                    )}
                  </>
                ) : (
                  <>
                    <p className="body-md">
                      This removes the custom model registration. Your local model files are not
                      deleted. Transcripts are kept, but job history loses the link to this model.
                    </p>
                    {installInfo.directory && (
                      <div className="path-box">
                        <span className="label-sm muted">Model path (not deleted)</span>
                        <span className="mono-sm mono-muted-strong break-all">
                          {installInfo.directory}
                        </span>
                      </div>
                    )}
                  </>
                )}

                {installInfo.busy_reason && (
                  <div className="notice notice-warning notice-inline">
                    <Icon name="warning" size={15} className="warning-icon" />
                    <span className="body-sm">
                      In use: {installInfo.busy_reason}. Wait for it to finish, then try again.
                    </span>
                  </div>
                )}
                {dialogError && <p className="body-sm error-text">{dialogError}</p>}
              </>
            )}
          </div>

          <footer className="modal-foot modal-foot-end">
            <button
              type="button"
              className="btn btn-tertiary"
              onClick={closeDialog}
              disabled={dialogBusy}
            >
              <span>Cancel</span>
            </button>
            <button
              type="button"
              className="btn btn-danger btn-sm"
              onClick={() => void confirmDialog()}
              disabled={dialogBusy || !installInfo || installInfo.in_use}
            >
              <span>
                {dialogBusy
                  ? dialogAction.kind === "uninstall"
                    ? "Uninstalling…"
                    : "Removing…"
                  : dialogAction.kind === "uninstall"
                    ? "Uninstall model"
                    : "Remove model"}
              </span>
            </button>
          </footer>
        </ModalDialog>
      )}
    </>
  );
}
