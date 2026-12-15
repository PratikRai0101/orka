const textStyle = (name) => [
  `var(--${name}-font-size)`,
  {
    lineHeight: `var(--${name}-line-height)`,
    letterSpacing: `var(--${name}-letter-spacing)`,
    fontWeight: `var(--${name}-font-weight)`,
  },
];

/** @type {import("tailwindcss").Config} */
module.exports = {
  content: {
    relative: true,
    files: ["./index.html", "./src/**/*.{ts,tsx}"],
  },
  // Keep previously shipped utilities available to rendered content such as
  // Mermaid, whose class names are supplied at runtime.
  safelist: [
    "absolute",
    "bg-hover",
    "grid",
    "grow",
    "invisible",
    "lowercase",
    "pointer-events-none",
    "shadow",
  ],
  theme: {
    colors: {
      transparent: "transparent",
      current: "currentColor",
      canvas: "var(--surface-primary)",
      sidebar: "var(--surface-primary)",
      panel: "var(--surface-secondary)",
      raised: "var(--surface-tertiary)",
      hover: "var(--state-hover)",
      line: "var(--border-default)",
      strong: "var(--border-focus)",
      foreground: "var(--text-primary)",
      secondary: "var(--text-secondary)",
      muted: "var(--text-tertiary)",
      inverse: "var(--text-on-solid)",
      selected: "var(--state-pressed)",
      surface: {
        tertiary: "var(--surface-tertiary)",
      },
    },
    extend: {
      fontWeight: {
        normal: "var(--font-weight-regular)",
        medium: "var(--font-weight-medium)",
        semibold: "var(--font-weight-semibold)",
      },
      fontFamily: {
        sans: ["Inter Variable", "sans-serif"],
        mono: ["Inter Variable", "sans-serif"],
      },
    },
    fontSize: {
      "heading-xs": textStyle("heading-xs"),
      "heading-settings": textStyle("heading-settings"),
      "body-caption": textStyle("body-caption"),
      "label-caption": textStyle("label-caption"),
      "label-badge": textStyle("label-badge"),
      "label-md": textStyle("label-md"),
      "label-item": textStyle("label-item"),
      "label-sm": textStyle("label-sm"),
      "label-xs": textStyle("label-xs"),
      "label-2xs": textStyle("label-2xs"),
      xs: [
        "var(--body-xs-font-size)",
        {
          lineHeight: "var(--body-xs-line-height)",
          letterSpacing: "var(--body-xs-letter-spacing)",
        },
      ],
      sm: [
        "var(--body-sm-font-size)",
        {
          lineHeight: "var(--body-sm-line-height)",
          letterSpacing: "var(--body-sm-letter-spacing)",
        },
      ],
      "heading-md": [
        "var(--heading-md-font-size)",
        {
          lineHeight: "var(--heading-md-line-height)",
          letterSpacing: "var(--heading-md-letter-spacing)",
          fontWeight: "var(--heading-md-font-weight)",
        },
      ],
      "heading-sm": [
        "var(--heading-sm-font-size)",
        {
          lineHeight: "var(--heading-sm-line-height)",
          letterSpacing: "var(--heading-sm-letter-spacing)",
          fontWeight: "var(--heading-sm-font-weight)",
        },
      ],
      "body-md": [
        "var(--body-md-font-size)",
        {
          lineHeight: "var(--body-md-line-height)",
          letterSpacing: "var(--body-md-letter-spacing)",
          fontWeight: "var(--body-md-font-weight)",
        },
      ],
      "body-sm": [
        "var(--body-sm-font-size)",
        {
          lineHeight: "var(--body-sm-line-height)",
          letterSpacing: "var(--body-sm-letter-spacing)",
          fontWeight: "var(--body-sm-font-weight)",
        },
      ],
      "body-xs": [
        "var(--body-xs-font-size)",
        {
          lineHeight: "var(--body-xs-line-height)",
          letterSpacing: "var(--body-xs-letter-spacing)",
          fontWeight: "var(--body-xs-font-weight)",
        },
      ],
      "body-2xs": [
        "var(--body-2xs-font-size)",
        {
          lineHeight: "var(--body-2xs-line-height)",
          letterSpacing: "var(--body-2xs-letter-spacing)",
          fontWeight: "var(--body-2xs-font-weight)",
        },
      ],
    },
  },
  plugins: [],
};
