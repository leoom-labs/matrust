# Set things up at the start

Open your app with a drive, a plot and a good first value.

[Watch the video](https://matrust.dev/course/2204-app-start/) (1:13)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **Every start begins with the same clicks**

   When the dashboard opens, it's empty. Nearly always, somebody then loads the same long drive. The app can do that on its own.

2. **A function that runs once**

   Select the window itself, it's called UIFigure. Its startup function runs once, when all parts are there and before anyone can click.

3. **Load the drive, if it's there**

   isfile checks that the file is in the folder. Then load puts the drive into UserData, the place where the button puts it too.

4. **Choose the first values**

   The label gets the name of the file. The slider starts at 60, in the middle, so people see at once what it's for. That's a default value.

5. **Draw with the function you have**

   The last line calls the slider's function. Only one function draws, so the start, the button and the slider always show the same kind of plot.

6. **The app opens with a plot**

   Run saves the app and starts it again. The curve is there without a click, with the red line at 60 minutes and 0.80 metres per second.

7. **Test it without the file**

   To test the other case, I give the file another name for a moment and start the dashboard by its name. It opens empty, as before, and there's no error. Try both cases whenever you write an if.
