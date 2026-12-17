/**
 * Application configuration
 */
component {

    this.name = "${NAME}";
    this.applicationTimeout = createTimeSpan(1, 0, 0, 0);
    this.sessionManagement = true;
    this.sessionTimeout = createTimeSpan(0, 0, 30, 0);

    public boolean function onApplicationStart() {
        return true;
    }

    public boolean function onRequestStart(required string targetPage) {
        return true;
    }

}
