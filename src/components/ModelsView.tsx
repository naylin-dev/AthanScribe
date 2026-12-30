import { useRef, useState } from "react";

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
import Icon from "./Icon";
import ModalDialog from "./ModalDialog";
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

type DialogKind = "uninstall" | "remove";

interface DialogAction {
  kind: DialogKind;
  model: ModelMetadata;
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

  const [dialogAction, setDialogAction] = useState<DialogAction | null>(null);
  const [installInfo, setInstallInfo] = useState<ModelInstallInfo | null>(null);
  const [infoError, setInfoError] = useState<string | null>(null);
  const [dialogError, setDialogError] = useState<string | null>(null);
  const [dialogBusy, setDialogBusy] = useState(false);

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
  const canSubmit = !submitting && !repickBlocked && !installInProgress && (
    isHfSource
      ? !checkingRepo && Boolean(inspection) && Boolean(hfBuild?.ok)
      : name.trim().length > 0 &&
        modelPath.trim().length > 0 &&
        (backend !== "qwen3_asr" ||
          (sourceKind === "local_file" && projectorPath.trim().length > 0))
  );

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
      const kept = options?.paths?.length
        ? selectionForPaths(result, options.paths)
        : [];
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
  const modelsErrorCard = error ? (
    <div className="empty-card" role="alert">
      <span className="empty-icon">
        <Icon name="alertTriangle" size={22} />
      </span>
      <h3>Could not load models</h3>
      <p>{error}</p>
      <button type="button" className="btn btn-secondary" onClick={onRefresh} disabled={loading}>
        <Icon name="refresh" size={15} className={loading ? "spin" : undefined} />
        {loading ? "Retrying…" : "Retry"}
      </button>
    </div>
  ) : null;

  return (
    <>
      <div className="page-head">
        <div>
          <h1>ASR models &amp; runtimes</h1>
          <p className="page-sub">
            Download curated Burmese speech models or register your own local weights and Hugging
            Face repos.
          </p>
        </div>
        <div className="page-actions">
          <button type="button" className="btn btn-secondary" onClick={onRefresh} disabled={loading}>
            <Icon name="refresh" size={15} className={loading ? "spin" : undefined} />
            {loading ? "Refreshing…" : "Refresh"}
          </button>
          <button
            type="button"
            className="btn btn-primary"
            onClick={() => {
              if (formOpen) {
                setFormOpen(false);
              } else {
                resetForm();
                setFormOpen(true);
              }
            }}
          >
            <Icon name="plus" size={15} />
            {formOpen ? "Close custom model form" : "Add custom model"}
          </button>
        </div>
      </div>

      <div className="notice-grid">
        <div className="notice-card notice-ruby">
          <span className="notice-icon">
            <Icon name="alertTriangle" size={18} />
          </span>
          <div>
            <h3>License &amp; catalog notice</h3>
            <p>
              The curated catalog only lists entries verified against upstream releases. The
              catalog Freococo and TinyASR entries are Apache-2.0. Weights you add or download
              yourself may carry non-commercial licenses such as <strong>CC BY-NC 4.0</strong>{" "}
              (for example SeamlessM4T v2); re-check upstream licenses before commercial use.
            </p>
          </div>
        </div>
        <div className="notice-card">
          <span className="notice-icon notice-icon-teal">
            <Icon name="cube" size={18} />
          </span>
          <div>
            <h3>Native ONNX vs Python sidecar</h3>
            <p>
              Local ONNX CTC models with a <code>vocab.json</code> run natively without Python, and
              downloaded Hugging Face ONNX + vocab models run natively too. The catalog TinyASR
              model runs natively in-process with its sibling <code>silero_vad.onnx.gz</code>.
              Qwen3-ASR GGUFs run locally through llama.cpp (<code>llama-server</code>) with their
              projector file. Legacy Hugging Face repo registrations use the Python sidecar even
              with a vocab file, and Seamless, whisper.cpp GGUF, Whisper-ONNX, and custom-sidecar
              models require the Python sidecar runtime.
            </p>
          </div>
        </div>
      </div>

      <h2 className="section-title">Model catalog &amp; installed weights</h2>

      {modelsErrorCard && models.length === 0 ? (
        modelsErrorCard
      ) : loading && models.length === 0 ? (
        <div className="empty-card" role="status">
          <span className="empty-icon">
            <Icon name="hourglass" size={22} />
          </span>
          <h3>Loading models…</h3>
          <p>Reading the local model catalog and installed weights.</p>
        </div>
      ) : models.length === 0 ? (
        <div className="empty-card">
          <span className="empty-icon">
            <Icon name="cube" size={22} />
          </span>
          <h3>No models registered yet</h3>
          <p>The curated catalog appears here at startup. Use Refresh or add a custom model.</p>
        </div>
      ) : (
        <>
          {modelsErrorCard}
          <ul className="model-grid">
            {models.map((model) => {
            const isCustom = model.source_kind !== "catalog";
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
            const percent =
              dl && dl.total_bytes && dl.total_bytes > 0
                ? Math.min(100, Math.round((dl.downloaded_bytes / dl.total_bytes) * 100))
                : null;
            const license = model.license ?? "unknown";
            const nonCommercial = license.includes("NC");

            return (
              <li key={model.id} className={`model-card ${isDownloading ? "is-downloading" : ""}`}>
                <div className="model-card-head">
                  <div className="model-name-wrap">
                    <h3>{model.name}</h3>
                    {isCustom && <span className="pill badge-custom">Custom</span>}
                  </div>
                  <span
                    className={`pill pill-dot ${
                      model.installed
                        ? "pill-success"
                        : isDownloading
                          ? "pill-teal"
                          : "pill-neutral"
                    }`}
                  >
                    {model.installed ? "Installed" : isDownloading ? "Downloading" : "Not installed"}
                  </span>
                </div>

                <div className="chip-row">
                  <span className="chip chip-backend">{modelRuntimeLabel(model)}</span>
                  <span className={nonCommercial ? "chip chip-ruby" : "chip"}>
                    {license}
                    {nonCommercial ? " · Non-commercial" : ""}
                  </span>
                  <span className="chip mono">{formatBytes(model.size_bytes)}</span>
                  {isHfDownload && badge.visible && (
                    <span className="chip chip-teal">{badge.label}</span>
                  )}
                  {isCustom && <span className="chip">Source: {modelSourceLabel(model.source_kind)}</span>}
                </div>

                <p className="model-desc">{model.description ?? model.id}</p>

                {toolHint && <p className="model-tool-hint">{toolHint}</p>}

                {(model.installed && model.model_path) ||
                model.vocab_path ||
                model.projector_path ||
                model.extra_args ? (
                  <div className="model-paths mono">
                    {model.installed && model.model_path && (
                      <span title={model.model_path}>Model: {model.model_path}</span>
                    )}
                    {model.vocab_path && <span title={model.vocab_path}>Vocab: {model.vocab_path}</span>}
                    {model.projector_path && (
                      <span title={model.projector_path}>Projector: {model.projector_path}</span>
                    )}
                    {model.extra_args && <span title={model.extra_args}>Args: {model.extra_args}</span>}
                  </div>
                ) : null}

                {dl && (
                  <div className="model-progress">
                    <div className="model-progress-top mono">
                      <span>
                        {formatBytes(dl.downloaded_bytes)}
                        {dl.total_bytes ? ` / ${formatBytes(dl.total_bytes)}` : ""}
                      </span>
                      {percent !== null && <span>{percent}%</span>}
                    </div>
                    <div
                      className="progress-track"
                      role="progressbar"
                      aria-label={`${model.name} download progress`}
                      aria-valuemin={0}
                      aria-valuemax={100}
                      aria-valuenow={percent ?? 0}
                    >
                      <div
                        className={`progress-fill is-teal ${percent === null ? "is-indeterminate" : ""}`}
                        style={percent !== null ? { width: `${percent}%` } : undefined}
                      />
                    </div>
                  </div>
                )}

                <div className="model-actions">
                  {isHfDownload ? (
                    <>
                      {isUpdating ? (
                        <button
                          type="button"
                          className="btn btn-danger btn-sm"
                          onClick={() => onCancel(model.id)}
                        >
                          <Icon name="xCircle" size={14} />
                          Cancel update
                        </button>
                      ) : (
                        badge.visible && (
                          <button
                            type="button"
                            className="btn btn-primary btn-sm"
                            onClick={() => void handleUpdate(model)}
                            disabled={!updateDecision.allowed}
                            title={updateDecision.reason ?? "Download the latest revision"}
                          >
                            <Icon name="refresh" size={14} />
                            Update
                          </button>
                        )
                      )}
                      {isDownloading ? (
                        <button
                          type="button"
                          className="btn btn-danger btn-sm"
                          onClick={() => onCancel(model.id)}
                        >
                          <Icon name="xCircle" size={14} />
                          Cancel download
                        </button>
                      ) : (
                        <>
                          {model.installed && (
                            <button
                              type="button"
                              className="btn btn-danger btn-sm"
                              onClick={() => void openDialog("uninstall", model)}
                              disabled={Boolean(busyReason)}
                              title={busyReason ?? "Delete the downloaded files for this model"}
                            >
                              <Icon name="trash" size={14} />
                              Uninstall
                            </button>
                          )}
                          <button
                            type="button"
                            className={`btn btn-sm ${model.installed ? "btn-secondary" : "btn-primary"}`}
                            onClick={() => onDownload(model.id)}
                            disabled={Boolean(busyReason)}
                            title={busyReason ?? undefined}
                          >
                            <Icon name="download" size={14} />
                            {model.installed ? "Re-download" : "Download"}
                          </button>
                        </>
                      )}
                      <button
                        type="button"
                        className="btn btn-secondary btn-sm"
                        onClick={() => void openDialog("remove", model)}
                        disabled={Boolean(busyReason)}
                        title={busyReason ?? "Remove this model and delete its app-owned files"}
                      >
                        <Icon name="trash" size={14} />
                        Remove
                      </button>
                    </>
                  ) : isCustom ? (
                    <button
                      type="button"
                      className="btn btn-secondary btn-sm"
                      onClick={() => void openDialog("remove", model)}
                      disabled={Boolean(busyReason)}
                      title={busyReason ?? "Remove this custom model registration"}
                    >
                      <Icon name="trash" size={14} />
                      Remove
                    </button>
                  ) : isDownloading ? (
                    <button
                      type="button"
                      className="btn btn-danger btn-sm"
                      onClick={() => onCancel(model.id)}
                    >
                      <Icon name="xCircle" size={14} />
                      Cancel download
                    </button>
                  ) : (
                    <>
                      {model.installed && (
                        <button
                          type="button"
                          className="btn btn-danger btn-sm"
                          onClick={() => void openDialog("uninstall", model)}
                          disabled={Boolean(busyReason)}
                          title={busyReason ?? "Delete the downloaded files for this model"}
                        >
                          <Icon name="trash" size={14} />
                          Uninstall
                        </button>
                      )}
                      <button
                        type="button"
                        className={`btn btn-sm ${model.installed ? "btn-secondary" : "btn-primary"}`}
                        onClick={() => onDownload(model.id)}
                        disabled={Boolean(busyReason)}
                        title={busyReason ?? undefined}
                      >
                        <Icon name="download" size={14} />
                        {model.installed ? "Re-download" : "Download"}
                      </button>
                    </>
                  )}
                </div>
              </li>
            );
          })}
        </ul>
        </>
      )}

      <section className="custom-model-card">
        <div className="custom-model-head">
          <div>
            <h2>Add custom model</h2>
            <p className="page-sub">
              Register a local model file or folder, or browse a Hugging Face repository and pick
              the files to download.
            </p>
          </div>
          {!formOpen && (
            <button
              type="button"
              className="btn btn-secondary btn-sm"
              onClick={() => setFormOpen(true)}
            >
              <Icon name="plus" size={14} />
              Open form
            </button>
          )}
        </div>

        {formOpen && (
          <div className="custom-form-body">
            <div className="form-two-col">
              <label className="field">
                <span className="field-label">Display name</span>
                <input
                  type="text"
                  value={name}
                  placeholder="e.g. Burmese News Whisper v3"
                  onChange={(event) => setName(event.target.value)}
                />
              </label>
              <div className="field">
                <label className="field-label" htmlFor="custom-model-backend">
                  Backend runtime
                </label>
                <div className="select-wrap">
                  <select
                    id="custom-model-backend"
                    value={backend}
                    onChange={(event) => selectBackend(event.target.value as ModelBackend)}
                  >
                    {(isHfSource ? HF_BACKEND_OPTIONS : BACKEND_OPTIONS).map((option) => (
                      <option key={option.value} value={option.value}>
                        {option.label}
                      </option>
                    ))}
                  </select>
                  <span className="select-caret">
                    <Icon name="chevronDown" size={14} />
                  </span>
                </div>
              </div>
            </div>

            <div className="field">
              <label
                className="field-label"
                htmlFor={isHfSource ? "model-source-repo" : "model-source-path"}
              >
                Model source
              </label>
              <div className="source-row">
                <div className="segmented source-seg" role="group" aria-label="Model source">
                  <button
                    type="button"
                    className={sourceKind === "local_file" ? "active" : ""}
                    aria-pressed={sourceKind === "local_file"}
                    onClick={() => selectSource("local_file")}
                  >
                    Local file
                  </button>
                  <button
                    type="button"
                    className={sourceKind === "local_dir" ? "active" : ""}
                    aria-pressed={sourceKind === "local_dir"}
                    onClick={() => selectSource("local_dir")}
                  >
                    Local folder
                  </button>
                  <button
                    type="button"
                    className={sourceKind === "hf_repo" ? "active" : ""}
                    aria-pressed={sourceKind === "hf_repo"}
                    onClick={() => selectSource("hf_repo")}
                  >
                    Hugging Face
                  </button>
                </div>
                {isHfSource ? (
                  <>
                    <input
                      type="text"
                      id="model-source-repo"
                      className="mono source-input"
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
                      className="btn btn-secondary"
                      onClick={() => void handleCheckRepository()}
                      disabled={checkingRepo || repoId.trim().length === 0}
                    >
                      {checkingRepo ? "Checking…" : "Check repository"}
                    </button>
                  </>
                ) : (
                  <>
                    <input
                      type="text"
                      id="model-source-path"
                      className="mono source-input"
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
                      className="btn btn-secondary"
                      onClick={() => void chooseModelPath()}
                    >
                      Browse…
                    </button>
                  </>
                )}
              </div>
              <p className="field-hint">
                {isHfSource
                  ? repickModel
                    ? `Re-picking files for ${repickModel.name}. Check the repository to see which files changed, then replace the model's files.`
                    : "Enter a Hugging Face owner/repo id and check it to see its files. Adding pins the chosen files and marks the model Not installed. No download happens yet."
                  : "Local files and folders must exist on this machine. Files are never modified or deleted by registration."}
              </p>
              {repoError && <p className="dialog-error">{repoError}</p>}
              {isHfSource && inspection && (
                <div className="hf-inspection">
                  <p className="field-hint">
                    Revision <code className="mono">{inspection.revision_sha.slice(0, 12)}</code>
                    {inspection.suggestions.backend
                      ? ` (suggested backend: ${backendLabel(inspection.suggestions.backend)})`
                      : ` (${inspection.suggestions.reason ?? "No usable files for this version yet."})`}
                  </p>
                  <ul className="hf-file-list">
                    {inspection.files.map((file) => (
                      <li
                        key={file.path}
                        className={`hf-file-row ${file.enabled ? "" : "is-disabled"}`}
                      >
                        <label className="hf-file-check">
                          <input
                            type="checkbox"
                            checked={file.enabled && selectedPaths.includes(file.path)}
                            disabled={!file.enabled}
                            onChange={() =>
                              setSelectedPaths((current) =>
                                toggleHfFile(current, file, inspection.files),
                              )
                            }
                          />
                          <span className="mono">{file.path}</span>
                        </label>
                        <span className="chip">{hfRoleLabel(file.role)}</span>
                        <span className="chip mono">{formatBytes(file.size_bytes)}</span>
                        {!file.enabled && (
                          <span className="hf-disabled-reason">
                            {file.disabled_reason ?? "Not supported by this version yet"}
                          </span>
                        )}
                      </li>
                    ))}
                  </ul>
                  {hfValidationReason && <p className="field-hint">{hfValidationReason}</p>}
                </div>
              )}
            </div>

            {!isHfSource && backend === "qwen3_asr" && (
              <label className="field">
                <span className="field-label">Projector file (mmproj GGUF)</span>
                <div className="input-with-btn">
                  <input
                    type="text"
                    className="mono"
                    value={projectorPath}
                    placeholder="/path/to/mmproj.gguf"
                    onChange={(event) => setProjectorPath(event.target.value)}
                  />
                  <button
                    type="button"
                    className="btn btn-secondary btn-sm"
                    onClick={() => void chooseProjectorPath()}
                  >
                    Browse…
                  </button>
                </div>
                <p className="field-hint">
                  Required for Qwen3-ASR: llama.cpp loads the main GGUF with its multimodal
                  projector.
                </p>
              </label>
            )}

            <div className="form-two-col">
              {isHfSource ? (
                <div className="field">
                  <label className="field-label" htmlFor="hf-vocab-file">
                    Vocabulary file (ONNX pair)
                  </label>
                  <div className="select-wrap">
                    <select
                      id="hf-vocab-file"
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
                    <span className="select-caret">
                      <Icon name="chevronDown" size={14} />
                    </span>
                  </div>
                </div>
              ) : (
                <label className="field">
                  <span className="field-label">Optional vocabulary / tokenizer file</span>
                  <div className="input-with-btn">
                    <input
                      type="text"
                      className="mono"
                      value={vocabPath}
                      placeholder="vocab.json or tokenizer.json"
                      onChange={(event) => setVocabPath(event.target.value)}
                    />
                    <button
                      type="button"
                      className="btn btn-secondary btn-sm"
                      onClick={() => void chooseVocabPath()}
                    >
                      Pick…
                    </button>
                  </div>
                </label>
              )}
              <label className="field">
                <span className="field-label">
                  {isHfSource ? "Optional extra arguments" : "Optional extra sidecar arguments"}
                </span>
                <input
                  type="text"
                  className="mono"
                  value={extraArgs}
                  placeholder="--beam 5 --hotwords 'my words'"
                  onChange={(event) => setExtraArgs(event.target.value)}
                />
              </label>
            </div>

            <div className="form-actions">
              {submitting && isHfSource && repickModelId && updatingModelId === repickModelId && (
                <button
                  type="button"
                  className="btn btn-danger"
                  onClick={() => onCancel(repickModelId)}
                >
                  <Icon name="xCircle" size={14} />
                  Cancel update
                </button>
              )}
              <button
                type="button"
                className="btn btn-secondary"
                onClick={() => {
                  resetForm();
                  setFormOpen(false);
                }}
                disabled={submitting}
              >
                Cancel
              </button>
              <button
                type="button"
                className="btn btn-primary"
                onClick={() => void handleSubmit()}
                disabled={!canSubmit}
              >
                {submitting
                  ? isHfSource
                    ? "Adding…"
                    : "Registering…"
                  : isHfSource
                    ? repickModelId
                      ? "Replace model files"
                      : "Add model"
                    : "Register model"}
              </button>
            </div>
          </div>
        )}
      </section>

      {dialogAction && dialogModel && (
        <ModalDialog
          className="confirm-modal"
          label="Model action"
          onEscape={closeDialog}
          escapeEnabled={!dialogBusy}
        >
            <div className="modal-head">
              <div className="confirm-title">
                <span className="confirm-icon">
                  <Icon name={dialogAction.kind === "uninstall" ? "trash" : "xCircle"} size={17} />
                </span>
                <h2>{dialogAction.kind === "uninstall" ? "Uninstall model?" : "Remove custom model?"}</h2>
              </div>
              <button
                type="button"
                className="icon-btn"
                onClick={closeDialog}
                disabled={dialogBusy}
                aria-label="Close dialog"
              >
                <Icon name="close" size={16} />
              </button>
            </div>

            <div className="modal-body">
              <p className="confirm-model">{dialogModel.name}</p>

              {infoError ? (
                <p className="dialog-error">{infoError}</p>
              ) : !installInfo ? (
                <p className="field-hint">Checking installed files…</p>
              ) : (
                <>
                  {dialogAction.kind === "uninstall" ? (
                    <>
                      <p className="dialog-text">
                        This deletes the downloaded files for this model. The registration stays
                        and the model can be downloaded again later. Transcripts and job history
                        are kept.
                      </p>
                      {installInfo.directory && (
                        <div className="path-box mono">
                          <span className="path-label">Folder</span>
                          {installInfo.directory}
                        </div>
                      )}
                      <p className="dialog-text">
                        Disk space to free:{" "}
                        <strong className="mono">
                          {installInfo.disk_bytes > 0
                            ? formatBytes(installInfo.disk_bytes)
                            : "no files found on disk"}
                        </strong>
                      </p>
                      {!installInfo.installed && (
                        <p className="field-hint">
                          This model is already uninstalled; confirming only clears its install
                          state.
                        </p>
                      )}
                    </>
                  ) : (
                    <>
                      {dialogModel.source_kind === "hf_download" ? (
                        <>
                          <p className="dialog-text">
                            This removes the registration and deletes the model&apos;s app-owned
                            downloaded files. Local files elsewhere are not touched. Transcripts
                            are kept, but job history loses the link to this model.
                          </p>
                          {installInfo.directory && (
                            <div className="path-box mono">
                              <span className="path-label">App-owned folder (deleted)</span>
                              {installInfo.directory}
                            </div>
                          )}
                        </>
                      ) : (
                        <>
                          <p className="dialog-text">
                            This removes the custom model registration. Your local model files are
                            not deleted. Transcripts are kept, but job history loses the link to
                            this model.
                          </p>
                          {installInfo.directory && (
                            <div className="path-box mono">
                              <span className="path-label">Model path (not deleted)</span>
                              {installInfo.directory}
                            </div>
                          )}
                        </>
                      )}
                    </>
                  )}

                  {installInfo.busy_reason && (
                    <p className="dialog-warning">
                      In use: {installInfo.busy_reason}. Wait for it to finish, then try again.
                    </p>
                  )}
                  {dialogError && <p className="dialog-error">{dialogError}</p>}
                </>
              )}
            </div>

            <div className="modal-foot">
              <button
                type="button"
                className="btn btn-secondary"
                onClick={closeDialog}
                disabled={dialogBusy}
              >
                Cancel
              </button>
              <button
                type="button"
                className="btn btn-danger"
                onClick={() => void confirmDialog()}
                disabled={dialogBusy || !installInfo || installInfo.in_use}
              >
                {dialogBusy
                  ? dialogAction.kind === "uninstall"
                    ? "Uninstalling…"
                    : "Removing…"
                  : dialogAction.kind === "uninstall"
                    ? "Uninstall model"
                    : "Remove model"}
              </button>
            </div>
        </ModalDialog>
      )}
    </>
  );
}
