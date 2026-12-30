import { createContext, useContext, useEffect, useState, type ReactNode } from "react";

const TaskClock = createContext<number>(Date.now());

export function TaskClockProvider({ children }: { readonly children: ReactNode }) {
  const [nowMs, setNowMs] = useState(Date.now);
  useEffect(() => {
    let timer: number | undefined;
    const start = () => {
      if (timer === undefined) timer = window.setInterval(() => setNowMs(Date.now()), 5000);
    };
    const stop = () => {
      if (timer !== undefined) {
        window.clearInterval(timer);
        timer = undefined;
      }
    };
    const onVisibility = () => {
      if (document.hidden) {
        stop();
      } else {
        setNowMs(Date.now());
        start();
      }
    };
    if (!document.hidden) start();
    document.addEventListener("visibilitychange", onVisibility);
    return () => {
      stop();
      document.removeEventListener("visibilitychange", onVisibility);
    };
  }, []);
  return <TaskClock.Provider value={nowMs}>{children}</TaskClock.Provider>;
}

export const useTaskClock = () => useContext(TaskClock);
