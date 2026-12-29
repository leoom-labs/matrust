% whole.m: from the motor voltage to the speed that the sensor on the body reads
motor; suspension; clc                          % the drive, and the springs with their numbers
link = [damper spring];                         % what joins the body and the wheel
springs = tf(tyre*link, conv([body link], [wheel damper spring+tyre]) - [0 0 conv(link, link)]);
sensor = tf(1, [0.05 1]);                       % the sensor smooths over 0.05 s
whole = ss(motor) * ss(springs) * ss(sensor);
