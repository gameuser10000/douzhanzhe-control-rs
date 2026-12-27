import type { Config } from "tailwindcss";

export default {
  content: ["./index.html", "./src/**/*.{ts,tsx}"],
  theme: {
    extend: {
      colors: {
        surface: {
          950: "#0a0b0f",
          900: "#10131a",
          850: "#151922",
          800: "#232832",
        },
        // 主题色随性能模式变化，变量定义见 index.css 的 [data-mode]
        accent: {
          200: "rgb(var(--accent-soft) / <alpha-value>)",
          300: "rgb(var(--accent-soft) / <alpha-value>)",
          400: "rgb(var(--accent) / <alpha-value>)",
          500: "rgb(var(--accent) / <alpha-value>)",
        },
      },
      borderRadius: {
        md: "2px",
        lg: "2px",
        xl: "3px",
      },
      boxShadow: {
        glow: "0 0 18px rgb(var(--accent) / 0.22)",
      },
    },
  },
  plugins: [],
} satisfies Config;
