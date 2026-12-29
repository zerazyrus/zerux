import { createFileRoute } from "@tanstack/react-router";
import { lazy, Suspense } from "react";

import { SidebarInset } from "../components/ui/sidebar";

const TasksPage = lazy(() =>
  import("../daily/pms/TasksPage").then((module) => ({ default: module.TasksPage })),
);

export const Route = createFileRoute("/_chat/tasks")({
  component: () => (
    <Suspense fallback={<SidebarInset className="h-dvh" />}>
      <TasksPage />
    </Suspense>
  ),
});
