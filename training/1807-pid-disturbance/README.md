# Reject a disturbance

A slope pushes the rover, and the controller pushes back.

[Watch the video](https://matrust.dev/course/1807-pid-disturbance/) (1:25)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **A slope pushes the rover**

   Our controller works on flat ground. Now the path goes down by 3 metres in every hundred. That pushes the motors like one volt more, and nobody asked for it. This is a disturbance.

2. **Add the speed sensor**

   The sensor smooths its readings over 0.05 seconds, so it belongs in the model too.

3. **P alone is not enough**

   This is how much too fast the rover gets on the slope. With P alone the error never goes away.

4. **I takes the rest away**

   An error that stays is a job for the I, so we switch to P and I and try the slope again. Now the speed comes back to its target, because I keeps adding up until nothing is left.

5. **D reacts early**

   Now add D, with a filter against noise. It sees the speed change and reacts at once. The error is three times smaller.

6. **What it costs**

   Now look at the price, which is the controller effort. It shows the voltage the controller asks for when we want one metre per second more. It starts near 2500 volts, and our battery has 24.

7. **Back to P and I**

   No battery can give that, so we go back to P and I and look at the effort once more. They ask for 87 volts, and even that is too much for the first moment. A later lesson adds a limit.

8. **Write the decision down**

   We stay with our calmer P and I from before, 40 and 200, and D is saved as zero. Before you trust a fast controller, look at its effort.
