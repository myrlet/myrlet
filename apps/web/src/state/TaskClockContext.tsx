import { createContext, useContext, useEffect, useState, type ReactNode } from "react";

const TaskClock = createContext<number>(Date.now());

export function TaskClockProvider({ children }: { readonly children: ReactNode }) {
  const [nowMs, setNowMs] = useState(Date.now);
  useEffect(() => {
    const timer = window.setInterval(() => setNowMs(Date.now()), 5000);
    return () => window.clearInterval(timer);
  }, []);
  return <TaskClock.Provider value={nowMs}>{children}</TaskClock.Provider>;
}

export const useTaskClock = () => useContext(TaskClock);
