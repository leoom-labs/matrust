# MatRust training kit

211 short lessons, about 283 minutes in all. Each folder holds the steps of one lesson, the full spoken text and its files.

All lessons follow one project: a small rover that inspects a factory hall. You plan its first drive, clean its log, fit its battery, filter its vibrations, control its speed and build its dashboard.

New to this kind of program? Work through the first six chapters in order. If you know MATLAB already, pick what you need: every lesson brings the files it starts with.

The rover and its readings are made up. The numbers in the videos are real results of MatRust on Linux. Use MatRust 0.1.6 or newer to follow along; many recordings still show 0.1.5 in the window. The voice is computer-generated.

## Getting started: the first numbers of the rover

Type a calculation, write a script, find help and arrange the window.

| Lesson | What you do | Length |
|---|---|---|
| [Type your first calculation](101-first-commands/README.md) | Calculate with names, and get an old line back with one key | 1:23 |
| [Find your way around the window](102-window-tour/README.md) | Know which page and which panel to look at, and when | 1:22 |
| [Write and run your first script](103-first-script/README.md) | Keep your numbers in a file and run them with one key | 1:26 |
| [Find a function and read its help](104-find-help/README.md) | Half a name, Tab and help lead you to the right function | 1:15 |
| [Work in the right folder](105-current-folder/README.md) | Why a script runs in one folder and not in the other | 1:03 |
| [Save your variables and get them back](106-save-workspace/README.md) | Keep the rover's numbers in a MAT file and load them later | 1:11 |
| [Arrange the window your way](107-arrange-window/README.md) | One window or many, light or dark, and the way back | 1:19 |
| [Open an app and get its result back](108-apps-tour/README.md) | Three areas and two buttons that most apps share | 1:22 |

## Arrays and tables: the first test drive

Build arrays, pick what you need from them and work with tables and text.

| Lesson | What you do | Length |
|---|---|---|
| [Build arrays without typing them](201-build-arrays/README.md) | Make a time axis and a speed profile from four short commands | 1:26 |
| [Pick rows, columns and blocks](202-pick-elements/README.md) | Read, change and delete parts of a matrix by row and column | 1:25 |
| [Filter values with a condition](203-filter-values/README.md) | Find, count and use the values that answer a yes or no question | 1:12 |
| [Edit values like in a spreadsheet](204-variable-editor/README.md) | Change cells, paste a block and undo it, then save the numbers | 1:19 |
| [Work with a table](205-tables/README.md) | Read a log, add a column, sort it and average by group | 1:14 |
| [Turn readings into minute values](206-time-tables/README.md) | Calculate with clock times and average a log minute by minute | 1:10 |
| [Pull numbers out of text](207-text/README.md) | Turn text messages into numbers you can calculate with | 1:20 |

## Import and clean data: the log of the long drive

Bring in files from a logger, find the bad readings and repair them.

| Lesson | What you do | Length |
|---|---|---|
| [Import a messy CSV file](301-import-file/README.md) | Turn a raw log into a table with names, dates and numbers | 1:15 |
| [Choose columns and their types](302-import-columns/README.md) | Import what you need, in the right type, without the bad rows | 1:26 |
| [Import one sheet of a workbook](303-import-excel/README.md) | Read one sheet of an Excel file and keep the import as a script | 1:12 |
| [Fill the gaps in your data](304-clean-gaps/README.md) | Find missing values, choose a rule for each sensor and fill them | 1:20 |
| [Treat outliers without guessing](305-clean-outliers/README.md) | Find the spikes in a signal and leave the real peaks alone | 1:17 |
| [Chain the cleaning steps](306-clean-steps/README.md) | Put cleaning steps in the right order and keep them as a script | 1:28 |

## Programming: tools for the rover

Write functions, loops and classes, and take the slow parts out.

| Lesson | What you do | Length |
|---|---|---|
| [Put your code into a function](401-functions/README.md) | Write a formula once and use it wherever you need it | 1:22 |
| [Write a loop, then do without it](402-loops/README.md) | Add up readings one by one, then let one function do it | 1:19 |
| [Keep mixed data together](403-structs-cells/README.md) | Put names, long columns and notes into one struct array | 1:16 |
| [Pass a function to a function](404-function-handles/README.md) | Write a loop once and hand it the calculation you need | 1:23 |
| [Handle an error in your script](405-handle-errors/README.md) | Let a script skip a broken file and tell you about it | 1:11 |
| [Write a small class](406-classes/README.md) | Keep a value and the code that changes it in one place | 1:22 |
| [Run a loop on several cores](407-parallel-loop/README.md) | Turn a slow for loop into a parfor loop and check the result | 1:09 |
| [Compare two versions of a script](408-compare-files/README.md) | Find every changed line and see which one matters | 1:21 |
| [Compare folders and MAT files](409-compare-folders/README.md) | See what has changed between a project and its backup | 1:12 |

## Find and fix mistakes: the range calculator is wrong

Read an error message, stop inside a function and follow a wrong number to its cause.

| Lesson | What you do | Length |
|---|---|---|
| [Go from the message to the line](501-read-error/README.md) | Read an error message, jump to the line and fix it | 1:12 |
| [Stop the code where it goes wrong](502-breakpoint/README.md) | Set a breakpoint and look at the values while the code waits | 1:07 |
| [Step through a function](503-step-through/README.md) | Follow the code line by line and find a wrong unit | 1:06 |
| [Stop only when it matters](504-stop-on-condition/README.md) | Give a breakpoint a condition, and stop where an error happens | 1:07 |
| [Find the slow line](505-profile/README.md) | Measure where the time goes, change one line and measure again | 1:02 |
| [See who calls the slow function](506-profile-calls/README.md) | Read self time, total time and callers, and save a report | 0:56 |

## Figures: show the test drive

Draw curves, surfaces and panels, read values from them and export them for a report.

| Lesson | What you do | Length |
|---|---|---|
| [Make a plot that explains itself](601-first-plot/README.md) | Give a curve its units, its names and something to compare it with | 1:28 |
| [Choose the right chart](602-chart-types/README.md) | Use dots, bars or a histogram, depending on your question | 1:27 |
| [Put several plots in one figure](603-panels/README.md) | Stack speed, current and voltage over one shared time axis | 1:22 |
| [See a power law on log axes](604-log-scales/README.md) | Turn a bent curve into a slope you can read | 1:20 |
| [Draw and turn a surface](605-surface/README.md) | See how speed and load together decide the range | 1:32 |
| [Read exact values from a curve](606-read-values/README.md) | Zoom in on the hill and ask the plot for single readings | 1:04 |
| [Change a figure without code](607-edit-figure/README.md) | Fix a title, the limits and a line by hand, and take it back | 1:31 |
| [Export a figure for a report](608-export/README.md) | Save a plot as PDF or PNG, by hand and from a script | 1:19 |
| [Save a figure and reopen it later](609-reopen-figure/README.md) | Keep a plot that you can still edit weeks later | 1:24 |
| [Fit a line on a plot](610-fit-on-plot/README.md) | Add a trend to a curve and judge it by what is left over | 1:22 |
| [Read a value between the points](611-fit-evaluate/README.md) | Ask a fit for a voltage nobody measured, and find its limits | 1:26 |
| [Read the statistics of a curve](612-plot-statistics/README.md) | Mean, median and maximum, and what a few bad readings do to them | 1:14 |

## Mathematics: weight, slope and suspension

Solve equations, integrate, interpolate and let the program do the algebra.

| Lesson | What you do | Length |
|---|---|---|
| [Solve a system of equations](701-linear-system/README.md) | Find several unknowns at once with the backslash | 1:28 |
| [Fit more measurements than unknowns](702-least-squares/README.md) | Find the best line through many readings with the backslash | 1:19 |
| [See what a matrix does](703-eigen-svd/README.md) | Get natural frequencies with eig, and find weak spots with svd | 1:20 |
| [Save memory with sparse matrices](704-sparse/README.md) | Store only the numbers that aren't zero, and solve large grids | 1:24 |
| [Let the computer do the algebra](705-symbolic/README.md) | Work with formulas first, and put the numbers in at the end | 1:23 |
| [Solve equations with symbols](706-symbolic-solve/README.md) | Turn a formula around, and write it for your report | 1:20 |
| [Integrate and interpolate data](707-integrate-interpolate/README.md) | Add up a measured curve, and read values between its points | 1:14 |
| [Draw a smooth curve through points](708-splines/README.md) | The Spline Tool turns 8 way points into one smooth route | 1:09 |
| [Smooth noisy points with a spline](709-spline-knots/README.md) | Turn 150 noisy positions into one calm curve | 1:18 |

## Optimize and solve: the best speed, the brake and the heat

Find the best value, solve differential equations and see heat spread through a plate.

| Lesson | What you do | Length |
|---|---|---|
| [Find the minimum of a function](801-optimize/README.md) | Let a solver find the speed that needs the least energy | 1:27 |
| [Keep the solution inside limits](802-constraints/README.md) | The best speed for the battery is too slow for the team | 1:23 |
| [Find the best mix](803-linear-program/README.md) | Which sensors fit on the rover, first in fractions, then in pieces | 1:25 |
| [Fit your own model to data](804-fit-model/README.md) | Write the formula yourself, and see why the first guess matters | 1:23 |
| [Escape a local minimum](805-global-minimum/README.md) | Two start points give two answers, so search the whole hall | 1:20 |
| [Describe how the rover speeds up](806-differential-equation/README.md) | One rule for the change is enough to get the whole curve | 1:19 |
| [Play with a parameter](807-ode-parameters/README.md) | Change the damper and see how the rover takes a bump | 1:26 |
| [Stop when something happens](808-ode-events/README.md) | An event ends the calculation when the rover stops | 1:23 |
| [Solve a stiff problem](809-ode-stiff/README.md) | The current takes milliseconds, the heat takes many minutes | 1:29 |
| [Calculate the heat in a plate](810-heat-plate/README.md) | Draw the plate, let the motor heat it, and find the hottest place | 1:31 |
| [Draw your own shape](811-pde-shape/README.md) | Cut a hole for the motor shaft into the mounting plate | 1:32 |
| [Set the edges of the plate](812-pde-boundary/README.md) | Hold an edge at 20 degrees or close it, and compare the heat | 1:16 |
| [Watch the heat spread](813-pde-time/README.md) | Start the motor at 20 degrees and follow the plate for ten minutes | 1:24 |
| [Find the modes of a membrane](814-pde-modes/README.md) | See how the rover's cover can swing, and keep it off the motor | 1:34 |

## Fit data and distributions: battery and motor life

Fit curves, surfaces and distributions, and judge how far to trust them.

| Lesson | What you do | Length |
|---|---|---|
| [Fit a curve to measurements](901-curve-fit/README.md) | Turn 46 readings into three numbers that you can work with | 1:27 |
| [Choose between two fits](902-compare-fits/README.md) | Judge a curve by its residuals and by adjusted R-square | 1:20 |
| [Fit when some points are wrong](903-fit-outliers/README.md) | Leave out odd readings, or let the fit give them less weight | 1:22 |
| [Fit your own equation](904-custom-equation/README.md) | Get numbers that say something about the battery | 1:23 |
| [Fit a surface](905-fit-surface/README.md) | Put two inputs and one output into a single formula | 1:18 |
| [Find the distribution of your data](906-distribution-fit/README.md) | See how long motors live and which curve describes that | 1:14 |
| [Check a distribution in the tails](907-judge-distribution/README.md) | Compare two fits where the first failures happen | 1:12 |
| [Use tests that ended too early](908-censored-data/README.md) | Count the motors that were still running when the test stopped | 1:14 |
| [Get a feeling for distributions](909-distributions/README.md) | Change the numbers and watch what they do to a motor's life | 1:15 |
| [Draw random samples](910-random-samples/README.md) | Let 1000 motors run in the computer before you buy two | 1:10 |

## Machine learning: what ground is this?

Teach a model from examples and test it on data it has never seen.

| Lesson | What you do | Length |
|---|---|---|
| [Predict a number from data](1001-regression/README.md) | Train a first model and read how far off it is | 1:23 |
| [Compare several regression models](1002-regression-compare/README.md) | Train four models on the same data and pick one | 1:32 |
| [Use the model on new data](1003-regression-use/README.md) | Export a trained model, test it on a new drive and save it | 1:29 |
| [Sort samples into classes](1004-classification/README.md) | Train a tree that names the ground under the rover | 1:22 |
| [See which classes are mixed up](1005-confusion/README.md) | Read a confusion matrix and a ROC curve | 1:17 |
| [Compare tree, neighbours and SVM](1006-classifiers/README.md) | Train three classifiers on the same folds and keep the best | 1:24 |
| [Do not trust the training score](1007-validation/README.md) | Tell a good model from one that learned its samples by heart | 1:13 |

## Neural networks and time series: predict the battery

Train neural networks and forecast a time series.

| Lesson | What you do | Length |
|---|---|---|
| [Train a small neural network](1101-network-fit/README.md) | Let a network learn the battery voltage and stop in time | 1:32 |
| [Choose the size of a network](1102-network-size/README.md) | Compare 2, 10 and 20 neurons on samples they never learned | 1:22 |
| [Recognize classes with a network](1103-network-classes/README.md) | Teach a network to name the ground and read its mistakes | 1:24 |
| [Find groups without labels](1104-clusters/README.md) | Sort shaking into groups when nobody has named them | 1:17 |
| [Predict the next values of a series](1105-network-series/README.md) | Forecast the motor temperature from its own past | 1:22 |
| [Test if a series is stationary](1106-stationary/README.md) | Use a unit root test and a first difference before a forecast | 1:22 |
| [Read the memory of a series](1107-correlogram/README.md) | Use ACF and PACF to see how many days count | 1:14 |
| [Forecast with an ARIMA model](1108-forecast/README.md) | Predict a week of energy and show how sure it is | 1:34 |
| [Model changing volatility](1109-volatility/README.md) | Forecast how rough a signal will be, hour by hour | 1:24 |

## Signals: what makes the rover shake?

Find the frequencies in a noisy signal and choose the right window.

| Lesson | What you do | Length |
|---|---|---|
| [Find the tones in a signal](1201-spectrum/README.md) | Turn a shaking curve into a few tones, and give each one a name | 1:27 |
| [Look at time and spectrum](1202-signal-analyzer/README.md) | Find out when a signal gets loud, and which tones are in it | 1:17 |
| [See a frequency change over time](1203-spectrogram/README.md) | Follow a motor while it speeds up, tone by tone | 1:25 |
| [Prepare a signal before you measure](1204-prepare-signal/README.md) | Take out drift and high tones, and keep only the samples you need | 1:23 |
| [Cut out the interesting part](1205-extract-region/README.md) | Compare two parts of one signal, each with its own spectrum | 1:13 |
| [Choose a window for the spectrum](1206-windows/README.md) | Make a weak tone visible beside two strong ones | 1:25 |
| [Read the numbers of a window](1207-window-numbers/README.md) | Read heights correctly, and put a window into your own code | 1:31 |

## Filter design: clean the shaking signal

Design a filter in the app, check it and use it on real readings.

| Lesson | What you do | Length |
|---|---|---|
| [Design a lowpass filter](1301-lowpass/README.md) | Keep the low tones of a signal and stop the high ones | 1:28 |
| [Clean a signal with your filter](1302-apply-filter/README.md) | Take the noise out of a signal without shifting it in time | 1:27 |
| [Remove 50 Hz hum](1303-notch/README.md) | Cut one tone out of a signal and leave the rest alone | 1:32 |
| [Let the tool find the order](1304-filter-spec/README.md) | Say what a filter may lose and get the smallest order for it | 1:28 |
| [Choose an IIR method](1305-iir-families/README.md) | Get a much lower order, and know what you pay for it | 1:30 |
| [FIR or IIR?](1306-fir-or-iir/README.md) | Get the same delay for every tone, and see what it costs | 1:19 |
| [Design an FIR with a window](1307-window-method/README.md) | One number decides between quiet ripples and a steep edge | 1:20 |
| [Let one band through](1308-bandpass/README.md) | Cut one band out of a signal and see what happens inside it | 1:35 |
| [Read phase, delay and step](1309-filter-views/README.md) | See how late a signal comes out, and what becomes of a jolt | 1:22 |
| [Check that a filter is stable](1310-poles-stability/README.md) | Find the poles, read them, and avoid a trap with rounded numbers | 1:20 |
| [Keep a high order accurate](1311-sections/README.md) | See direct form fail, and store a filter as sections instead | 1:27 |
| [Get the envelope of a signal](1312-special-filters/README.md) | Turn a swelling tone into one line, and see how fast it changes | 1:33 |
| [Draw your own frequency response](1313-any-shape/README.md) | Lift the weak end of a sensor back up with a filter of your own | 1:28 |
| [Use the design again](1314-reuse-filter/README.md) | Turn finished filters into one function that cleans every new log | 1:25 |
| [Compare two filters](1315-compare-filters/README.md) | Put both lowpass filters in one plot and see where they differ | 1:28 |
| [See what a filter does to timing](1316-filter-delay/README.md) | Read how long each tone waits and what becomes of a knock | 1:05 |

## Wavelets and sound: a bearing begins to knock

Clean up sound and find short knocks that a spectrum hides.

| Lesson | What you do | Length |
|---|---|---|
| [Read and look at a sound file](1401-sound-file/README.md) | Find a knock in a recording, and see how high it sounds | 1:24 |
| [Remove noise, keep the edges](1402-denoise/README.md) | Take hum and hiss out of a sound, and leave the knocks sharp | 1:29 |
| [Compare two ways to denoise](1403-denoise-compare/README.md) | Soft or hard, and why a lowpass would lose the knock | 1:23 |
| [Split a signal into its parts](1404-split-signal/README.md) | Find out what is fast and what is slow in one curve | 1:29 |
| [Split a signal without wavelets](1405-split-methods/README.md) | Let EMD and VMD find the borders in the signal itself | 1:18 |
| [See when a tone occurs](1406-scalogram/README.md) | Read a scalogram, and know which part of it you can trust | 1:20 |
| [Rebuild one part of a signal](1407-rebuild-region/README.md) | Cut out a single knock, and find out where it comes from | 1:24 |

## Digital radio: the rover calls home

Send bits through noise and count the errors.

| Lesson | What you do | Length |
|---|---|---|
| [Read a bit error curve](1501-bit-errors/README.md) | See how many bits a radio link loses, and pick a modulation | 1:26 |
| [Check the theory by simulation](1502-simulate-errors/README.md) | Send random bits through noise, count the errors and compare | 1:16 |
| [Build a radio waveform](1503-radio-waveform/README.md) | Turn random bits into a radio signal, see its points and its width | 1:13 |
| [Damage a signal on purpose](1504-impairments/README.md) | See what noise, a wrong frequency and a bad mixer do to the points | 1:15 |
| [Shape the pulses and read the eye](1505-pulse-shape/README.md) | Make the radio signal narrow with a root raised cosine filter | 1:19 |
| [Build an OFDM signal](1506-ofdm/README.md) | Send video on 64 slow carriers and keep the echoes out | 1:27 |

## Images: the rover looks at a plate

Measure, repair and count things in pictures.

| Lesson | What you do | Length |
|---|---|---|
| [Look into an image](1601-image-viewer/README.md) | Read single pixels, zoom in and measure a distance in a photo | 1:10 |
| [Fix the contrast and crop](1602-contrast-crop/README.md) | Make a dark photo readable and keep only the part you need | 1:22 |
| [Cut an object out of an image](1603-segment/README.md) | Turn a photo into a mask that holds only the bright metal | 1:19 |
| [Select an area by clicking](1604-flood-fill/README.md) | Mark a rust patch with one click and find the right tolerance | 1:33 |
| [Separate objects that touch](1605-touching-objects/README.md) | Split two washers that a mask counts as one | 1:15 |
| [Refine a mask](1606-refine-mask/README.md) | Clean up a mask step by step and turn the steps into a function | 1:32 |
| [Count and measure objects](1607-measure-regions/README.md) | Get the number, area and shape of every object in a mask | 1:17 |
| [Keep only the objects you want](1608-filter-regions/README.md) | Filter regions by area and shape until only the bolts are left | 1:01 |
| [Select one colour](1609-color-mask/README.md) | Find the red marker on a photo with hue and saturation | 1:15 |
| [Choose the right colour space](1610-color-spaces/README.md) | Compare RGB and HSV on photos with and without a red marker | 1:26 |
| [Process a folder of images](1611-many-images/README.md) | Improve the contrast of twelve photos in one run | 1:01 |
| [Run your own function on a folder](1612-batch-own-function/README.md) | Count the bolts on every photo and find the incomplete plates | 1:19 |

## Cameras, video and volumes: better eyes

Line up pictures, calibrate a camera, read video and look inside a volume.

| Lesson | What you do | Length |
|---|---|---|
| [Align two images](1701-align-images/README.md) | Put two photos of the same plate exactly on top of each other | 1:20 |
| [Compare ways to align](1702-align-methods/README.md) | Test two kinds of movement and find a new crack in the plate | 1:17 |
| [Calibrate a camera](1703-calibrate-camera/README.md) | Find out how a camera draws the world, from photos of a board | 1:23 |
| [Improve a calibration](1704-camera-errors/README.md) | Remove the worst picture, straighten a photo, see the camera | 1:22 |
| [Take a frame out of a video](1705-video/README.md) | Play a short video, step through it and keep one picture | 1:17 |
| [Open a DICOM series](1706-dicom/README.md) | Load a scan, step through its slices and read its metadata | 1:22 |
| [Look inside a volume](1707-volume/README.md) | Load a scan, turn it and make the housing transparent | 1:15 |
| [Show surface or inside](1708-volume-styles/README.md) | Use three views of one scan and know what each one shows | 1:24 |
| [Slice a volume](1709-volume-slices/README.md) | Cut a scan with three planes and measure a worn tooth | 1:13 |

## Control: hold the speed

Identify a system, tune a controller and check that it stays stable.

| Lesson | What you do | Length |
|---|---|---|
| [Get a model from measurements](1801-identify/README.md) | Turn a test drive into a formula for the rover's speed | 1:24 |
| [Check a model on fresh data](1802-validate-model/README.md) | Find out if a model has learnt the rover or only the noise | 1:14 |
| [Choose the kind of model](1803-model-types/README.md) | Two numbers that say what the motor is like | 1:23 |
| [Describe a system and test it](1804-transfer-function/README.md) | Write the motor as a transfer function, then try it out | 1:18 |
| [Compare systems side by side](1805-compare-systems/README.md) | See what ten more kilos do to the rover | 1:20 |
| [Tune a PID controller](1806-tune-pid/README.md) | Let the rover hold its speed by itself | 1:22 |
| [Reject a disturbance](1807-pid-disturbance/README.md) | A slope pushes the rover, and the controller pushes back | 1:25 |
| [Read the stability margins](1808-stability-margins/README.md) | How much delay can the speed control take? | 1:14 |
| [Shape the loop by hand](1809-design-loop/README.md) | Stop the rover at one point, with one gain | 1:20 |
| [Add a lead to gain phase](1810-lead/README.md) | Stop faster without rolling past the point | 1:08 |
| [Design against requirements](1811-requirements/README.md) | Turn two wishes into limits you can see | 1:13 |
| [Make a model smaller](1812-reduce-model/README.md) | Seven numbers inside the model, and four are enough | 1:17 |
| [Keep the modes you need](1813-reduce-methods/README.md) | Choose by hand what a small model remembers | 1:27 |

## Limits and rules: drive like a careful driver

Plan ahead with limits and turn rules of thumb into a controller.

| Lesson | What you do | Length |
|---|---|---|
| [Let the controller look ahead](1901-predictive/README.md) | Build a predictive controller for a motor and try it out | 1:30 |
| [Respect the limits of the motor](1902-predictive-limits/README.md) | Give a controller its limits and see what they cost | 1:30 |
| [Trade speed for calm](1903-predictive-weights/README.md) | Change one weight and compare a fast with a gentle controller | 1:28 |
| [Describe a quantity with words](1904-fuzzy/README.md) | Turn a distance into near, middle and far for a fuzzy controller | 1:30 |
| [Write the rules](1905-fuzzy-rules/README.md) | Write braking rules as sentences and see how they decide together | 1:30 |
| [See the whole behaviour](1906-fuzzy-surface/README.md) | Check a fuzzy controller as one surface and use it in your code | 1:06 |

## Block diagrams: a model of the drive

Build a block diagram, as in Simulink, and run it.

| Lesson | What you do | Length |
|---|---|---|
| [Run a ready model](2001-run-example/README.md) | See what a block diagram is before you build one | 1:23 |
| [Build your first model](2002-first-model/README.md) | Connect four blocks and see how fast the motor gets going | 1:33 |
| [Change a block](2003-block-parameters/README.md) | Give blocks clear names and let them read their values | 1:28 |
| [Turn an equation into blocks](2004-equation-to-blocks/README.md) | Build a spring and a damper from two integrators and feedback | 1:20 |
| [Close the loop with a PID block](2005-pid-model/README.md) | Let the model measure its speed and correct the voltage itself | 1:31 |
| [Read a scope](2006-read-scope/README.md) | Zoom into a curve, show two signals and read the last value | 1:05 |
| [Record signals and compare runs](2007-log-signals/README.md) | Keep the curves of two runs and lay one over the other | 1:12 |
| [Tidy a diagram](2008-tidy-model/README.md) | Move, name and undo until anybody can follow the signal | 1:06 |
| [Group blocks into a subsystem](2009-subsystem/README.md) | Put the parts of the motor into one block and look inside | 1:06 |
| [Give a subsystem its own dialog](2010-mask/README.md) | Turn the load of the rover into a field that anybody can fill in | 1:21 |
| [Limit and switch a signal](2011-discontinuities/README.md) | Give the model a real battery and make the rover stop at once | 1:29 |
| [Fix a model that will not run](2012-model-errors/README.md) | Read three messages and repair one fault after the other | 1:21 |

## Block diagrams: the whole rover

Model the whole rover, compare solvers and exchange models with Simulink.

| Lesson | What you do | Length |
|---|---|---|
| [Choose a solver](2101-solvers/README.md) | One model with a very fast part and a very slow one | 1:28 |
| [Mix sample times](2102-discrete/README.md) | A controller that works in steps, and a motor that never waits | 1:26 |
| [Switch a part of the model on and off](2103-enabled-subsystem/README.md) | The controller works only while the drive button is pressed | 1:17 |
| [Feed in your own data](2104-workspace-signals/README.md) | A real drive as the input, and the model against the measurement | 1:30 |
| [Use a designed filter in a model](2105-filter-in-model/README.md) | A noisy speed sensor, and the lowpass from the Filter Designer | 1:08 |
| [Keep two versions in one model](2106-variants/README.md) | Try a better controller without throwing the old one away | 1:22 |
| [Use a model inside a model](2107-model-reference/README.md) | Left and right wheel share one drive, and a change counts for both | 1:29 |
| [Run a model from a script](2108-model-script/README.md) | Seven loads, seven runs, one picture, and a model from commands | 1:10 |
| [Write your own block](2109-own-block/README.md) | A braking rule in a few lines of code, as a block in the model | 1:24 |
| [Describe behaviour with states](2110-state-chart/README.md) | Drive and stop: a chart decides what the rover is doing | 1:34 |
| [Switch a fan with two limits](2111-cooling-fan/README.md) | A chart cools the motor, with one limit for on and one for off | 1:28 |
| [Time and actions in a chart](2112-chart-events/README.md) | Stop, wait three seconds for the photo, and drive back | 1:30 |
| [Bring in a Simulink file](2113-exchange-models/README.md) | Open a gearbox from somebody else, check it, and read a refusal | 1:28 |
| [Save a model for others](2114-save-exchange/README.md) | One model in two formats, and a check that both give the same | 1:19 |

## Build your own app: the rover's dashboard

Give your script buttons, sliders and plots of its own.

| Lesson | What you do | Length |
|---|---|---|
| [Lay out an app](2201-app-layout/README.md) | Arrange a window with a button, a label and a plot | 1:24 |
| [Make a button do something](2202-app-callback/README.md) | Write a callback that loads a drive and draws it in your window | 1:20 |
| [Connect a slider to a plot](2203-app-slider-plot/README.md) | Drag a slider through a log and read the value at any moment | 1:29 |
| [Set things up at the start](2204-app-start/README.md) | Open your app with a drive, a plot and a good first value | 1:13 |
| [Use lists, switches and tabs](2205-app-components/README.md) | Let people choose what the app shows, on two pages | 1:29 |
| [Save the app as a file](2206-app-share/README.md) | Check your app, pass it on and start it with one word | 1:19 |
| [Build a small app in code](2207-app-code/README.md) | Write a range calculator with a window, a button and a plot | 1:29 |

## Without the window: a report every night

Run scripts from the command line and share your work.

| Lesson | What you do | Length |
|---|---|---|
| [Run a script from a terminal](2301-command-line/README.md) | Get the numbers of a drive with one line and without a window | 1:12 |
| [Let the report run at night](2302-automate/README.md) | Put the commands into a shell script that survives a broken log | 1:27 |
| [Time your own code](2303-benchmark/README.md) | Measure two versions of one calculation and read the table | 1:10 |
| [Run a script in the browser](2304-browser/README.md) | Show your first script to someone who has nothing installed | 0:59 |
| [Share a script as a link](2305-share-link/README.md) | Send a script that runs on the other side, and look back | 1:06 |
