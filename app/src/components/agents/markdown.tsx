import { memo } from 'react';
import ReactMarkdown, { type Components, type Options } from 'react-markdown';
import remarkGfm from 'remark-gfm';
import rehypeHighlight from 'rehype-highlight';
import { cn } from '../../lib/cn';
import './markdown-code.css';

// Element → Kite-token classes. Kite has no typography plugin, so the
// answer's markdown is styled here explicitly. Links open in the system
// browser (the Tauri shell's default for target=_blank).
const components: Components = {
  p: ({ children }) => <p className="my-1.5 leading-relaxed">{children}</p>,
  strong: ({ children }) => <strong className="font-semibold text-foreground">{children}</strong>,
  h1: ({ children }) => <h1 className="mb-1.5 mt-3 text-base font-semibold">{children}</h1>,
  h2: ({ children }) => <h2 className="mb-1.5 mt-3 text-sm font-semibold">{children}</h2>,
  h3: ({ children }) => <h3 className="mb-1 mt-2.5 text-sm font-semibold">{children}</h3>,
  ul: ({ children }) => <ul className="my-1.5 list-disc space-y-0.5 pl-5 marker:text-muted-foreground">{children}</ul>,
  ol: ({ children }) => <ol className="my-1.5 list-decimal space-y-0.5 pl-5 marker:text-muted-foreground">{children}</ol>,
  blockquote: ({ children }) => (
    <blockquote className="my-2 border-l-2 border-border-bright pl-3 text-muted-foreground">{children}</blockquote>
  ),
  a: ({ href, children }) => (
    <a href={href} target="_blank" rel="noreferrer" className="text-accent underline-offset-2 hover:underline">
      {children}
    </a>
  ),
  code: ({ className, children }) =>
    // Labeled fenced blocks carry a language-* class; unlabeled fences and
    // inline code don't, so markdown-code.css strips chip styling under pre.
    className ? (
      <code className={className}>{children}</code>
    ) : (
      // Tight padding keeps commas/periods next to the chip and stops chips
      // from inflating the line height; clone paints wrapped lines too.
      <code className="rounded-[4px] bg-surface px-[0.32em] py-[0.12em] font-mono text-[0.84em] leading-[1.4] [box-decoration-break:clone]">
        {children}
      </code>
    ),
  pre: ({ children }) => (
    <pre className="my-2 overflow-x-auto rounded-lg border border-border bg-surface p-3 font-mono text-xs leading-relaxed">
      {children}
    </pre>
  ),
  table: ({ children }) => (
    <div className="my-2 overflow-x-auto">
      <table className="w-full border-collapse text-xs">{children}</table>
    </div>
  ),
  th: ({ children }) => <th className="border border-border px-2 py-1 text-left font-medium">{children}</th>,
  td: ({ children }) => <td className="border border-border px-2 py-1">{children}</td>,
  hr: () => <hr className="my-3 border-border" />,
};

const plugins = [remarkGfm];
// highlight.js via rehype (common languages only, auto-detect off so
// unlabeled blocks stay plain). Colors come from markdown-code.css.
const rehypePlugins: Options['rehypePlugins'] = [[rehypeHighlight, { detect: false }]];

// Memoized: while a turn streams, only the last text block's string
// changes, so earlier blocks skip re-parsing.
// `className` lets a caller match its own type scale (e.g. chats use 13px)
// without duplicating the element → class map above.
export const Markdown = memo(function Markdown({ text, className = 'text-sm' }: { text: string; className?: string }) {
  return (
    <div className={cn('agent-md text-foreground break-words', className)}>
      <ReactMarkdown remarkPlugins={plugins} rehypePlugins={rehypePlugins} components={components}>
        {text}
      </ReactMarkdown>
    </div>
  );
});
