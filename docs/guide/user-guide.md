# MatRust alpha user guide

MatRust is a desktop numerical workspace written in Rust. It runs a subset of the MATLAB language. This guide is for engineers and students who already know some MATLAB.

[Install](#2-install-and-start) · [Desktop](#3-the-desktop) · [Scripts](#4-scripts-and-functions) · [Figures](#5-figures) · [Data files](#6-data-files) · [Tools](#7-filter-designer-and-block-diagram) · [Limits](#8-compatibility-limits) · [Help](#9-getting-help-and-reporting-problems)

## 1. What MatRust supports

The desktop and the `matrust` command line share a numerical engine. The desktop adds an editor, figures, workspace and file browsers, and tools such as Filter Designer and Block Diagram. Language and toolbox coverage varies by function. Type `help name` to check the available syntax, or browse over 2,700 entries in the [function reference](../../assets/help/functions.md).

| Topic | Examples |
| --- | --- |
| Language | `if/elseif/else`, `for`, `while`, `switch`, `try/catch`, `break`, `continue`, `return`, `global`, anonymous functions and function handles (`@sin`, `@(x) x.^2`), user functions with `nargin` and `nargout`, `eval`, `feval`. |
| Types | Double, single, `int8` to `int32` and `uint8` to `uint32`, `int64` and `uint64`, logical, complex, char, string arrays, cells, structs, tables, categorical arrays, `containers.Map`, `inputParser`. |
| Arrays | N-D indexing such as `cube(:,:,2)`, `sparse`, `full`, `zeros`, `ones`, `eye`, `linspace`, `reshape`, `repmat`, `cat`, `circshift`, `sort`, `sortrows`, `unique`, `ismember`, `union`, `intersect`, `find`, `any`, `all`, `accumarray`, `meshgrid`, `sub2ind`. Indexing, indexed assignment, growth and deletion (`A(1:10,:)=[]`). |
| Linear algebra | Real and complex solves using `A\b`. Other operations include `det`, `inv`, `lu`, `qr`, `chol`, `eig`, `svd`, `expm`, `pinv`, `rank`, `null`, `kron`, `norm`, `cond`. |
| Math and statistics | Elementwise functions, `mod`, `rem`, `gamma`, `erf`, `besselj`, `primes`, `gcd`, `sum`, `mean`, `median`, `std`, `var`, `cumsum`, `cov`, `corrcoef`, `polyfit`, `polyval`, `roots`, `conv`, `interp1`, `spline`, `rand`, `randn`, `randi`. |
| Text | `sprintf`, `fprintf`, `num2str`, `mat2str`, `strsplit`, `strjoin`, `strrep`, `strtrim`, `regexp`, `regexprep`, `strcmp`, `upper`, `str2double`, `sscanf`, `dec2bin`. Try `upper(["red","blue"])`. |
| Signals | `fft`, `ifft`, `filter`, `filtfilt`, `conv`, `fir1`, `butter`, `butter_sos`, `cheby1`, `freqz`, `grpdelay`, `impz`, window functions, `chirp`, `square`, `upfirdn`. |
| ODE, integration, optimisation | `ode45`, `ode23`, `ode15s`, `integral`, `integral2`, `quad`, `trapz`, `cumtrapz`, `fminsearch`, `fzero`, `fminbnd`, `optimset`. `fminsearch`, `fzero` and `fminbnd` accept handles such as `@(x) x.^2`. |
| Data structures | `struct`, `fieldnames`, `isfield`, `rmfield`, `cellfun`, `arrayfun`, `cell2mat`, `struct2cell`, `containers.Map`. |
| Plots | `plot`, `scatter`, `bar`, `stairs`, `stem`, `semilogx`, `semilogy`, `loglog`, `subplot`, `tiledlayout`, `legend`, `grid`, `xlim`, `ylim`, `axis`, `plot3`, `surf`, `image`, `histogram`, `text`, `colorbar`. |
| Files | `.mat` save/load, `readmatrix`, `writematrix`, `fopen`, `fprintf`, `fgetl`, `fileread`, `savefig`, `openfig`, `saveas`, `exportgraphics`. |
| Dates and time | `datetime`, `datenum`, `datestr`, `datevec`, `weekday`, `clock`, `tic`, `toc`. |

Try this in the Command Window to inspect the second page of a three-dimensional array and display a sparse matrix in full.

```matlab
cube = reshape(1:24, [2 3 4]);
disp(cube(:,:,2))
S = sparse([1 2], [2 1], [3 4], 2, 2);
disp(full(S))
```

### Run and output limits

- Desktop and command line runs have no default step or total output limit. A single displayed value can use up to 32 MiB. End assignments with a semicolon to suppress output and display just a slice of a large result.
- The browser console accepts up to 64 KiB of UTF-8 code and limits a run to 1,000,000 steps and 10 seconds. Stop and timeout reset the browser session.
- The browser engine limits output to 2,000 entries or 2 MiB, with a 2 MiB limit per displayed value. The web console receives up to 1 MiB of UTF-8 text plus a truncation notice. For long results, print summaries or use the desktop.

### Editing in the browser

- Select lines and press **Tab** to indent them by four spaces. Empty lines stay empty. Press **Esc**, then **Tab**, to move to the next control.
- Press **Ctrl+Enter** or **⌘+Enter** to run. **Stop** cancels the run and clears variables and figures.
- When a shared link replaces your edits, use **Restore previous script** to get them back. If session storage is available, the tab can keep one recovery draft. Copy important scripts elsewhere before closing the tab.
- Focus the Command Window and press **Ctrl+A** or **⌘A** to select the displayed page. For multiple pages, **Save output** downloads all the returned text and any error message.

## 2. Install and start

### Windows desktop

1. Download the Windows zip from the [Releases page](https://github.com/leoom-labs/matrust/releases).
2. Unzip it to a folder you can write to, for example `C:\MatRust`.
3. Run `matrust-desktop.exe`.

The zip also holds `matrust.exe` (command line) and `matrust-pdf-worker.exe`. The desktop uses the PDF worker to preview PDF and EPS files. Keep it in the same folder as `matrust-desktop.exe`; the desktop looks for it only there.

The desktop remembers your session: open scripts (up to 32) and the active one, the Current Folder, recent files (up to 20), command history (up to 200 commands), panel layout, theme, the toolstrip tab, export settings, open figures, workspace variables and the open block model.

Linux and macOS: download the matching archive from the same page. The macOS build is unsigned: the first time, right-click `matrust-desktop` in Finder and choose Open.

### Command line

```
matrust                          interactive console (type exit or quit to leave)
matrust script.mr                run a script file
matrust --eval "disp(2+2)"       run one expression
matrust -batch "disp(2+2)"       run without interactive input
matrust script.mr --threads 4    limit the worker threads
matrust script.mr --svg out.svg  save the current plot as SVG
matrust script.mr --max-steps N  stop the run after N execution steps
matrust --help
```

- `matrust script.m` also works.
- `--threads N` takes a value from 1 to 64. The default is the number of CPU cores, capped at 8.
- Runs have no step limit. Ctrl+C stops the running calculation (a script then exits with an error; the console returns to its prompt). A second Ctrl+C within 2 seconds quits. `--max-steps N` puts a step limit back for automated runs.
- A script file larger than 1 MB is rejected.
- Function files are looked up in the script's folder, or in the current folder for `--eval` and the console.
- A failing script prints its output so far, then `Error: ...`, and exits with a non-zero code.

## 3. The desktop

### Navigation

Choose **Command**, **Editor**, **Figures** or **Apps** on the toolstrip. Open **Menu** for File, Workspace, Tools and Layout. Press **Ctrl+K** to search actions and syntax, then **Esc** to return. **Ctrl+/** shows shortcuts. **Ctrl+F6** and **Ctrl+Shift+F6** move forward and back between visible work areas.

### Command Window

Type at the prompt below the output. **Enter** runs complete input or adds a line to an unfinished command. **Shift+Enter** always adds a line. Use **Tab** for completion and **Up** or **Down** on the first or last line to recall commands. You can also choose a command from **History**.

Use `clc` to clear output, `whos` to list variables and `clear` to remove them. The desktop keeps the newest 20,000 output entries within a 32 MiB budget. Choose **Stop** to interrupt a calculation at its next cancellation check.

### Editor

- **F5** or **Ctrl+Enter** runs the active script, including unsaved edits, even when the command prompt has focus. **F9** runs the selected text.
- **Ctrl+F** finds text and **Ctrl+H** opens replace.
- **Ctrl+S** saves, **Ctrl+Shift+S** saves as and **Ctrl+Alt+S** saves all scripts.
- **Ctrl+Tab** and **Ctrl+Shift+Tab** switch script tabs. Opening a script leaves it ready to edit. Reopening a file already in a tab keeps your unsaved changes.

### Figure

Plots from scripts and the Command Window appear in figure tabs. The Figures mode holds the figure actions. Ctrl+click a point on a plot to inspect the nearest original sample. The "Sample inspection" window shows the axes, series, sample index and X/Y values. Figure edits can be undone and redone.

### Workspace

The Workspace lists names, sizes and classes. Double-click a variable or press **Enter** to open it. In the list, **F2** starts a rename and **Enter** confirms it. Use **Ctrl+click** or **Shift+click** to select multiple variables. **Delete** asks for confirmation.

#### Variable Editor

- In a numeric grid, click or use the arrow keys to select a cell. Drag or Shift-click to extend the selection. **Ctrl+A** selects all. Use **Ctrl+C** and **Ctrl+V** to copy and paste.
- For editable cells, type a value or press **F2** or double-click to edit. **Enter** commits and **Esc** cancels. **Tab** moves right and **Shift+Tab** moves left within the row. While editing, these keys submit the value first. Movement stops at the row edges without wrapping.
- In the value field, use **Apply cell** or **Enter** to save. Selecting a different cell also applies the value to the original cell. If validation fails, correct the original value or press **Esc** in the field. Copy reads the saved value.
- The grid can hold up to 256 input events while an edit finishes. If a failed edit or an overflow discards waiting input, check the saved cells and click a cell before continuing.
- When copying from cell arrays, the editor quotes text such as `001` so it stays text when pasted into another cell. Open a nested array to copy its values. For character arrays, **Copy text row** copies readable text and **Copy selection** copies escaped UTF-16 units.
- Right-click for available row and column operations. Some types open read-only. To inspect a page of an N-D array, use an expression such as `cube(:,:,1)` in the Command Window.
- **Ctrl+Z** undoes an edit. **Ctrl+Y** or **Ctrl+Shift+Z** redoes it. The editor keeps up to **20 undo steps per variable** and shares **256 MiB across all variables’ undo and redo histories**. Older edits can be evicted. An edit larger than the budget can apply without undo. Reassigning a variable from a script or the prompt invalidates its edit history.

### Current Folder

Open scripts, data and figures from **Files**. Filter the file list by name or use **Refresh** to reread the folder. Look in **More** for additional actions. **Ctrl+L** focuses the address field and **Alt+Up** opens the parent folder. Relative paths for `load`, `save` and `readmatrix` resolve from the Current Folder.

### Layout and theme

Use **Menu > Layout** to change appearance and panel arrangement. Reset layout keeps your documents and data.

### Status bar, empty states and About

- The status bar at the bottom shows what the app is doing ("Ready", "Running... Press Stop to cancel", "Completed in N ms") and the number of variables.
- With no script open, the Editor shows New script and Open script links and your recent files. With no figure, the figure panel shows a hint.
- Help > About MatRust shows the version and third-party notices.

## 4. Scripts and functions

### File types

- `.mr` is MatRust's own script and function file. New scripts are saved as `.mr` by default.
- `.m` files still open, run and save. Saving a file that was opened as `.m` keeps the `.m` name.
- If the folder holds both `name.mr` and `name.m`, `name.mr` wins.

### Running

- In the Editor, Run script (F5 or Ctrl+Enter) runs the whole text as it is in the editor, including unsaved changes. Run selection (F9) runs only the selected text.
- From the command line, `matrust myscript.mr`.
- Typing a script's name in the Command Window runs it.
- `mfilename`, `fileparts` and `fullfile` work for path handling. Running does not change the Current Folder.

### Functions

```
function [s, p] = sumprod(a, b)
    s = a + b;
    p = a * b;
end
```

- A function file has the same name as the function: `sumprod.mr` in the Current Folder.
- Local helper functions can follow the main function in the same file.
- `nargin`, `nargout` and `return` work. Each call has a private workspace.
- Nesting is limited to 32 call levels.
- Each function file must be under 1 MB.

### Structs, cells, handles, try/catch and switch

```
s.name = 'Ada';
s.scores = [90 85 77];
disp(mean(s.scores))
t = struct('a', {1, 2, 3});          % 1x3 struct array

c = {1, 'two', [3 4 5]};
c{end+1} = {6};

sq = @(x) x.^2;
disp(sq(4))
disp(cellfun(@(v) numel(v), c))
disp(arrayfun(@(k) k*2, 1:4))

try
    error('demo:bad', 'Value %d is bad', 7);
catch err
    disp(err.identifier)
    disp(err.message)
end

for k = 1:3
    switch k
        case 1
            disp('one')
        case {2, 3}
            disp('two or three')
        otherwise
            disp('other')
    end
end
```

`switch` works on numbers and on text. See [MAT files](#mat-files) for an example of saving and loading a struct.

### Errors

An error stops the run and prints a message. Output produced before the error is kept. The Command Window shows the error in red. In the Editor, the line number of the failing line turns red, and a "Go to error" button jumps to it.

Common messages name the unsupported piece, for example "Supported saveas formats: ...". They are intended to tell you what to change.

### Benchmarking

- `matrust bench` times the built-in suite. `--script myscript.m` or `--op "y = f(x);"` times your own code.
- `--share FILE.json` prints MatRust's numbers for a public GitHub issue that you submit yourself.
- Method, every option and how to read the table: [BENCHMARKS.md](../../BENCHMARKS.md). What sharing sends: [privacy](../privacy.md).

## 5. Figures

### Creating plots

```
x = 0:0.01:1;
figure(1);
subplot(2,1,1); plot(x, sin(2*pi*5*x), 'LineWidth', 2);
title('Sine'); xlabel('t'); grid on
subplot(2,1,2); stairs(x, round(x*4)/4);
```

- `plot`, `scatter`, `bar`, `stairs`, `stem`, `semilogx`, `semilogy`, `loglog`, `hold on/off`, `legend`, `grid`, `xlim`, `ylim`, `axis`, `title`, `xlabel`, `ylabel`.
- `subplot(rows,cols,index)` and `subplot('Position',[l b w h])`.
- `tiledlayout(rows,cols)`, `tiledlayout('flow')`, `nexttile`, `sgtitle`.
- Complex input to `plot(Z)` draws real against imaginary.
- Colours of new series follow the light or dark theme unless you set them.

### Saving figures

| Command | Result |
| --- | --- |
| `savefig('name.mrfig')` | MatRust native editable figure. |
| `savefig('name.fig')` | MATLAB `.fig` (restricted to what MatRust can write: 2-D axes). |
| `openfig('name.mrfig')` | Opens the figure. `.mfig` (the older MatRust extension) and `.fig` also open. |

`savefig('name')` with no extension writes `name.fig`, as in MATLAB. In the desktop, Save figure suggests `.mrfig` for a new figure. It offers `.fig` only when the figure fits what MatRust can write. Saving a figure that already has a file keeps that file's format.

### Exporting images

```
saveas(gcf, 'plot.png')
saveas(gcf, 'plot', 'svg')
exportgraphics(gcf, 'plot.png', 'Resolution', 300)
```

`saveas` formats: `fig`, `png`, `jpg`/`jpeg`, `svg`, `pdf`, `bmp`, `tif`/`tiff`/`tiffn`, and `epsc` (colour EPS; only when given as an explicit format argument). Monochrome and Level-2 EPS, EMF, and MATLAB M/MFIG pairs are rejected.

`exportgraphics` writes a tight crop of the figure. File types: PNG, JPEG, TIFF, PDF and SVG. Options: 'Resolution', 'ContentType' and 'BackgroundColor' (white, current or 'none' only). 'Append', custom background colours, 'Colorspace', size, padding and units are not available.

Raster, PDF and EPS export need the `plot-export` build feature, which the desktop build includes. SVG works in every build. In the desktop, Export figure offers PNG, JPEG, SVG, PDF, colour EPS, TIFF, BMP, plot data CSV and a MATLAB plot script. You pick a size (64 to 8192 pixels per side, up to 32 million pixels) and can export all open figures to a folder. Copy figure puts an image on the clipboard.

## 6. Data files

### MAT files

Save a struct, then load it into a new variable. Calling `load` without assigning its result puts the selected variables directly in the workspace.

```matlab
s = struct('z', 3);
save('data.mat', 's')
clear s
data = load('data.mat');
disp(data.s.z)
```

- MAT versions include `-v6`, `-v7` (default) and `-v7.3` (HDF5). Use `-nocompression` only with `-v7`. Appending with `-append` is unsupported.
- Convert string arrays with `cellstr` before saving. See `help save` for character limits and numeric text export with `-ascii`.
- In the desktop use **Menu > File > Load workspace…** or **Menu > Workspace > Save workspace**.

### CSV, text and spreadsheets

```matlab
A = [1 2; 3 4];
writematrix(A, 'out.csv');
disp(readmatrix('out.csv'))
```

- For text files, separators include commas, semicolons, tabs and whitespace. Set `'Delimiter'` explicitly or pass import options from `detectImportOptions` for missing values and data ranges.
- Read a spreadsheet range with `readmatrix('data.xlsx','Sheet','Results','Range','B2:D20')`. Use `writematrix` for text output such as CSV. Choose a fresh filename to avoid replacing an existing file.
- For interactive import choose **Menu > Workspace > Import data…**.

### Other file types the desktop opens

The desktop previews images and PDF files. EPS previews require Ghostscript. See [Block Diagram](#block-diagram) for model formats.

## 7. Filter Designer and Block Diagram

### Filter Designer

1. Create a signal in the Command Window with `t = 0:1/1000:1; x = sin(2*pi*5*t) + 0.5*sin(2*pi*200*t);`.
2. Open **Menu > Tools > Filter Designer**. Set up a Butterworth lowpass filter with order 4, sample rate 1000 Hz and cutoff 30 Hz in **Specs**. Inspect the response in **Analysis**.
3. In **Output**, set **Signal** to `x` and choose **filter**. The filtered signal is plotted and stored in `y`, replacing any previous value. The 200 Hz component should be attenuated.
4. Use **Copy script** or **Save script…** to reuse the design. **Add to block model** transfers a supported filter to the model.

### Block Diagram

Open **Menu > Tools > Block Diagram > Open Block Diagram** or choose **Menu > File > New model**. The native model format is `.mrsim`. The editor can open and save a subset of `.slx` models and import `.mdl` files. Check the imported blocks and connections before simulating.

To build and run a model from a script, connect a constant to an output port and inspect the first simulation time.

```matlab
new_system('demo');
add_block('simulink/Sources/Constant','demo/c','Value','2');
add_block('simulink/Sinks/Out1','demo/y');
add_line('demo','c/1','y/1');
out = sim('demo','StopTime','1');
disp(out.tout(1))
```

## 8. Compatibility limits

- Store a `classdef` value or handle class in a file named for the class, such as `Meter.m` or `Meter.mr`. Check the supported class features before porting a project.
- Only eligible numeric and logical `parfor` bodies run in parallel. Other bodies can run serially. See `help parfor`.
- Array shapes, accepted data types and name-value options vary by function. Test a small representative input before processing a large dataset.
- Check the [file format restrictions](#6-data-files) before saving and the [browser limits](#run-and-output-limits) before running long scripts online.

## 9. Getting help and reporting problems

- `help` in the Command Window prints a short summary of supported syntax.
- `help name` (or `doc name`) prints a help page. Every supported function has a page, and `assets/help/functions.md` lists them all. For your own function files it prints the leading `%` comment lines.
- `matrust --help` prints the same summary, plus the command-line usage.
- Ctrl+/ lists navigation shortcuts.
- Error messages state what is unsupported. Copy the message when reporting.

Report issues at https://github.com/leoom-labs/matrust/issues (see `CONTRIBUTING.md` for what to include).

When you report a problem, include the MatRust version (Help > About MatRust), operating system and version, the script or steps, and the full error text.
