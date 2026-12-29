import type { ComponentPropsWithRef } from "react";

type NativeButton = ComponentPropsWithRef<"button">;

export function Button({ type = "button", variant, size, className, children, ...props }: NativeButton & {
  variant?: "primary" | "ghost" | "danger";
  size?: "sm";
}) {
  const classes = ["button", variant && `button-${variant}`, size && `button-${size}`, className];
  return <button type={type} className={classes.filter(Boolean).join(" ")} {...props}>
    <span className="control-content">{children}</span>
  </button>;
}

export function IconButton({ label, className, ...props }: Omit<NativeButton, "aria-label"> & { label: string }) {
  return <button type="button" className={className ? `icon-button ${className}` : "icon-button"} aria-label={label} {...props} />;
}
