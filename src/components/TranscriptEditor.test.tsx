import { useState } from "react";
import { describe, expect, it, vi } from "vitest";
import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";

import type { JobTranscript, TranscriptSegment } from "../types";
import { invokeMock, mockTauriCommand } from "../test/tauriMocks";
import TranscriptEditor from "./TranscriptEditor";

const baseSegment: TranscriptSegment = {
  id: 7,
  run_id: "run-1",
  chunk_id: null,
  chunk_index: 0,
  start_ms: 0,
  end_ms: 1500,
  raw_text: "Original transcript",
  edited_text: null,
  speaker: null,
  created_at: 1_700_000_000_000,
  updated_at: 1_700_000_000_000,
};

function makeTranscript(): JobTranscript {
  return {
    job: {
      id: "job-1",
      source_path: "/audio/sample.wav",
      status: "completed",
      duration_ms: 1500,
      error: null,
      created_at: 1_700_000_000_000,
      updated_at: 1_700_000_000_000,
    },
    run_id: "run-1",
    runs: [
      {
        id: "run-1",
        job_id: "job-1",
        model_id: "mock-model",
        status: "completed",
        error: null,
        created_at: 1_700_000_000_000,
        updated_at: 1_700_000_000_000,
      },
    ],
    segments: [baseSegment],
  };
}

function EditorHarness({
  initialTranscript,
  onSegmentUpdated,
  notify,
}: {
  initialTranscript: JobTranscript;
  onSegmentUpdated: (segment: TranscriptSegment) => void;
  notify: (kind: "success" | "error" | "info", message: string) => void;
}) {
  const [transcript, setTranscript] = useState(initialTranscript);

  const handleUpdated = (updated: TranscriptSegment) => {
    onSegmentUpdated(updated);
    setTranscript((current) => ({
      ...current,
      segments: current.segments.map((segment) =>
        segment.id === updated.id ? updated : segment,
      ),
    }));
  };

  return (
    <TranscriptEditor
      transcript={transcript}
      modelLabel="Mock model"
      theme="dark"
      onToggleTheme={vi.fn()}
      onSegmentUpdated={handleUpdated}
      notify={notify}
      onOpenExport={vi.fn()}
      onNewJob={vi.fn()}
    />
  );
}

describe("TranscriptEditor smoke", () => {
  it("renders supplied segment data with accessible controls", () => {
    render(
      <EditorHarness
        initialTranscript={makeTranscript()}
        onSegmentUpdated={vi.fn()}
        notify={vi.fn()}
      />,
    );

    expect(screen.getByRole("heading", { name: "sample.wav" })).toBeTruthy();
    expect(screen.getByText("Original transcript")).toBeTruthy();
    expect(screen.getByRole("button", { name: "Edit segment 001" })).toBeTruthy();
  });

  it("saves an edited segment through mocked invoke and shows the successful state", async () => {
    const user = userEvent.setup();
    const onSegmentUpdated = vi.fn<(segment: TranscriptSegment) => void>();
    const notify = vi.fn<(kind: "success" | "error" | "info", message: string) => void>();
    const updatedSegment: TranscriptSegment = {
      ...baseSegment,
      edited_text: "Updated transcript",
      updated_at: baseSegment.updated_at + 1,
    };
    let receivedArgs: Record<string, unknown> | undefined;
    mockTauriCommand("update_segment_text", (args) => {
      receivedArgs = args;
      return updatedSegment;
    });

    render(
      <EditorHarness
        initialTranscript={makeTranscript()}
        onSegmentUpdated={onSegmentUpdated}
        notify={notify}
      />,
    );

    await user.click(screen.getByRole("button", { name: "Edit segment 001" }));
    const textarea = screen.getByLabelText("Transcript text for segment 001");
    await user.clear(textarea);
    await user.type(textarea, "Updated transcript");
    await user.click(screen.getByRole("button", { name: "Save" }));

    await waitFor(() => {
      expect(onSegmentUpdated).toHaveBeenCalledWith(updatedSegment);
    });
    expect(invokeMock).toHaveBeenCalledWith("update_segment_text", {
      segmentId: 7,
      editedText: "Updated transcript",
    });
    expect(receivedArgs).toEqual({ segmentId: 7, editedText: "Updated transcript" });
    expect(notify).toHaveBeenCalledWith("success", "Segment #001 saved");
    expect(await screen.findByText("Updated transcript")).toBeTruthy();
    expect(screen.getByText("Segment #001 saved")).toBeTruthy();
    expect(screen.queryByLabelText("Transcript text for segment 001")).toBeNull();
  });
});
