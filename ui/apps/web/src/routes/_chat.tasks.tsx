import { createFileRoute } from "@tanstack/react-router";
import { lazy, Suspense } from "react";

const TasksPage = lazy(() =>
  import("../daily/pms/TasksPage").then((module) => ({ default: module.TasksPage })),
);

export const Route = createFileRoute("/_chat/tasks")({
  component: () => (
    <Suspense>
      <TasksPage />
    </Suspense>
  ),
});
