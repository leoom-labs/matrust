# Make a button do something

Write a callback that loads a drive and draws it in your window.

[Watch the video](https://matrust.dev/course/2202-app-callback/) (1:20)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **A button that does nothing yet**

   The rover's dashboard has a button for loading a drive, but nothing happens when you press it. It still needs a callback. That's a function which runs when something happens in the window.

2. **Connect the button to a function**

   Select the button. ButtonPushedFcn stands for the moment it's pressed. Such a moment is called an event. The plus sign writes an empty function for it.

3. **Open the function in the Code View**

   Press Code, and the whole file opens in the Code View. App Designer looks after these lines, and this box is ours. The word app stands for the window, so app dot FileLabel is our label.

4. **Ask for a file**

   uigetfile lets people choose a file. If they press Cancel, it returns a zero, and we stop right there. Without this line, Cancel would end in an error.

5. **Load it, name it, draw it**

   Now the chosen file is loaded. The label shows its name, and plot draws into our own axes, because they stand first in the brackets.

6. **Run the app for the first time**

   Run saves the app and starts it. The window looks like our layout. Press the button, a window for files opens, and I take the long drive.

7. **The first drive on the dashboard**

   Here is its speed, minute by minute, over two hours. The label names the file. From now on, nobody has to open a script for that.
