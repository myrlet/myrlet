/**
 * Category scope for the authenticated workspace.
 *
 * Owns the current category, derives its loaded Task list and counts, and falls
 * back to `general` or the first category when the current one disappears.
 */

import { useCallback, useEffect, useMemo, useState } from "react";

import type { SnapshotTaskSummary } from "../api/types";
import {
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
  const [selectedCategory, setSelectedCategory] = useState<string | null>(fallbackCategory);

  useEffect(() => {
    setSelectedCategory((current) => {
      if (
        current !== null &&
        categories.some((category) => category.name === current)
      ) {
        return current;
      }
      return fallbackCategory;
    });
  }, [categories, fallbackCategory]);

  const currentCategory =
    selectedCategory !== null &&
    categories.some((category) => category.name === selectedCategory)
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
