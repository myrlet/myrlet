/**
 * Category scope for the authenticated workspace.
 *
 * Owns the current scope, derives its loaded Task list and counts, and falls
 * back to `general` or the first category when the current one disappears.
 * `ALL_TASKS` is a real scope — every loaded Task — while the first frame still
 * lands on one concrete category so the Board never opens on the whole atlas by
 * surprise.
 */

import { useCallback, useEffect, useMemo, useState } from "react";

import type { SnapshotTaskSummary } from "../api/types";
import {
  ALL_TASKS,
  buildTaskCategoryModel,
  defaultTaskCategory,
  scopeTasksToCategory,
} from "../model/taskCategories";

export function useTaskCategories(tasks: readonly SnapshotTaskSummary[]) {
  const { categories, effectiveCategoryByTaskId } = useMemo(
    () => buildTaskCategoryModel(tasks),
    [tasks],
  );
  const fallbackCategory = useMemo(
    () => defaultTaskCategory(categories),
    [categories],
  );
  /* The spatial canvas opens on the whole loaded set; a category is a
     narrowing the operator chooses, never a silent default. */
  const [selectedCategory, setSelectedCategory] = useState<string | null>(ALL_TASKS);

  useEffect(() => {
    setSelectedCategory((current) => {
      if (
        current !== null &&
        (current === ALL_TASKS || categories.some((category) => category.name === current))
      ) {
        return current;
      }
      return fallbackCategory;
    });
  }, [categories, fallbackCategory]);

  const currentCategory =
    selectedCategory !== null &&
    (selectedCategory === ALL_TASKS ||
      categories.some((category) => category.name === selectedCategory))
      ? selectedCategory
      : fallbackCategory;

  const scopedTasks = useMemo(
    () => scopeTasksToCategory(tasks, effectiveCategoryByTaskId, currentCategory),
    [currentCategory, effectiveCategoryByTaskId, tasks],
  );

  const setCategory = useCallback((category: string) => {
    setSelectedCategory(category);
  }, []);

  return {
    categories,
    effectiveCategoryByTaskId,
    currentCategory,
    setCategory,
    scopedTasks,
  };
}
