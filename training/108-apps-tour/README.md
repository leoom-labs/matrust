# Open an app and get its result back

Three areas and two buttons that most apps share.

[Watch the video](https://matrust.dev/course/108-apps-tour/) (1:22)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **A small model for the app**

   The rover's numbers are loaded again. How fast does its motor react? I turn the gain and the time constant into a small model and call it motor.

2. **Open an app**

   The Apps page lists all the apps, each with a line about its job. Linear System Analyzer shows how a model reacts, so I open it.

3. **The same three areas**

   Inputs are on the left, and my model is already there. In the middle is the view, and on the right is the output. Most apps are built like this.

4. **Change an input, the view follows**

   One plot is enough here. It shows the speed after one volt is switched on. I set the final time to two seconds, and the curve is drawn again right away.

5. **Read the result**

   The speed levels off at about 0.05 metres per second. The rise time is 0.43 seconds, so the motor reacts fast.

6. **Keep the steps as a script**

   Generate script writes the same work as code. I give the file a name that tells me later what it does, and save it.

7. **Look at the script**

   The new file is in the list on the Command page, and a double click opens it. These few lines repeat the work without the app.

8. **Take the numbers with you**

   Export to workspace hands over the numbers behind the curve, 255 points in all. The speed is now y and the time is t. Inputs, view, output, then take the result with you: that works in most apps.
