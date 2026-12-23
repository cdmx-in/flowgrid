pipeline {
  agent { docker { image 'alpine:3' } }
  stages {
    stage('Go') { steps { sh "echo build ${env.BUILD_NUMBER} for $BRANCH_NAME and \$HOME" } }
  }
}
