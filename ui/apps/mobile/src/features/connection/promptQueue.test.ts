import { describe, expect, it } from "vite-plus/test";

import { createPromptQueue } from "./promptQueue";

function recordingQueue() {
  const shown: string[] = [];
  const answers: Array<(outcome: "done" | "retry" | "later") => void> = [];
  const queue = createPromptQueue<{ id: string }>((prompt, answer) => {
    shown.push(prompt.id);
    answers.push(answer);
  });
  return {
    shown,
    queue,
    answer: (outcome: "done" | "retry" | "later") => answers.at(-1)!(outcome),
  };
}

describe("createPromptQueue", () => {
  it("shows one prompt at a time and offers a failed one again before the rest", () => {
    const { answer, queue, shown } = recordingQueue();
    queue.offer([{ id: "a" }, { id: "b" }]);
    queue.offer([{ id: "a" }]);
    expect(shown).toEqual(["a"]);

    answer("retry");
    expect(shown).toEqual(["a", "a"]);
    answer("done");
    expect(shown).toEqual(["a", "a", "b"]);
  });

  it("holds a deferred prompt until the next offer", () => {
    const { answer, queue, shown } = recordingQueue();
    queue.offer([{ id: "a" }, { id: "b" }]);
    answer("later");
    expect(shown).toEqual(["a"]);
    queue.offer([]);
    expect(shown).toEqual(["a", "a"]);
  });

  it("forgets a dropped prompt, so it can be offered again", () => {
    const { answer, queue, shown } = recordingQueue();
    queue.offer([{ id: "a" }, { id: "b" }]);
    queue.drop(({ id }) => id === "b");
    answer("done");
    expect(shown).toEqual(["a"]);
    queue.offer([{ id: "b" }]);
    expect(shown).toEqual(["a", "b"]);
  });
});
